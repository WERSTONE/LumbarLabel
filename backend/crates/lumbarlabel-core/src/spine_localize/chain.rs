//! Chain dynamic programming, anatomy features and multi-hypothesis ranking.

use std::collections::BTreeMap;

use crate::models::VERTEBRAE;

use super::candidates::CoarseCand;
use super::geom::LevelGeom;
use super::params::{PairCfg, Params};
use super::preprocess::bilinear_at;

// ---------------------------------------------------------------------------
// Pairwise cost and DP
// ---------------------------------------------------------------------------

pub(super) fn pairwise_cost_vals(
    ax: f64,
    ay: f64,
    alam: f64,
    aphi: f64,
    bx: f64,
    by: f64,
    blam: f64,
    bphi: f64,
    ci: [f64; 2],
    cj: [f64; 2],
    cfg: &PairCfg,
) -> f64 {
    let lam = 0.5 * (alam + blam);
    let ang = 0.5 * (aphi + bphi).to_radians();
    let (c, s) = (ang.cos(), ang.sin());
    let d = [cj[0] - ci[0], cj[1] - ci[1]];
    let ex = lam * (c * d[0] - s * d[1]);
    let ey = lam * (s * d[0] + c * d[1]);
    let rx = (bx - ax) - ex;
    let ry = (by - ay) - ey;
    let sig_p = (cfg.sigma_pos_rel * 300.0 * lam).max(cfg.sigma_pos_min);
    let cpos = 0.5 * (rx * rx + ry * ry) / (sig_p * sig_p);
    let cl = 0.5
        * ((blam.max(1e-6) / alam.max(1e-6)).ln() / cfg.sigma_lam).powi(2);
    let dphi = ((bphi - aphi + 180.0).rem_euclid(360.0)) - 180.0;
    let cang = 0.5 * (dphi / cfg.sigma_phi).powi(2);
    cfg.w_pair * (cfg.w_pos * cpos + cfg.w_lam * cl + cfg.w_phi * cang)
}

struct DpCostTable {
    /// `costs[k][kk]` is a row-major matrix `j * prev_len + i` of pairwise
    /// costs between a candidate `i` at level `kk` and candidate `j` at `k`.
    costs: Vec<Vec<Option<Vec<f64>>>>,
}

impl DpCostTable {
    fn build(
        geoms: &BTreeMap<String, LevelGeom>,
        pools: &BTreeMap<String, Vec<CoarseCand>>,
        params: &Params,
    ) -> Self {
        let cfg = params.pair_cfg();
        let l_count = VERTEBRAE.len();
        let mut costs: Vec<Vec<Option<Vec<f64>>>> = (0..l_count)
            .map(|_| (0..l_count).map(|_| None).collect())
            .collect();
        for k in 0..l_count {
            let Some(geom_k) = geoms.get(VERTEBRAE[k]) else {
                continue;
            };
            let Some(cur) = pools.get(VERTEBRAE[k]) else {
                continue;
            };
            if cur.is_empty() {
                continue;
            }
            for kk in 0..k {
                let Some(geom_kk) = geoms.get(VERTEBRAE[kk]) else {
                    continue;
                };
                let Some(prev) = pools.get(VERTEBRAE[kk]) else {
                    continue;
                };
                if prev.is_empty() {
                    continue;
                }
                let mut matrix = vec![0.0f64; prev.len() * cur.len()];
                for (j, cj) in cur.iter().enumerate() {
                    let base = j * prev.len();
                    for (i, ci) in prev.iter().enumerate() {
                        matrix[base + i] = pairwise_cost_vals(
                            ci.x,
                            ci.y,
                            ci.lam,
                            ci.phi,
                            cj.x,
                            cj.y,
                            cj.lam,
                            cj.phi,
                            geom_kk.centroid,
                            geom_k.centroid,
                            &cfg,
                        );
                    }
                }
                costs[k][kk] = Some(matrix);
            }
        }
        Self { costs }
    }
}

fn dp_select_core(
    geoms: &BTreeMap<String, LevelGeom>,
    pools: &BTreeMap<String, Vec<CoarseCand>>,
    params: &Params,
    table: Option<&DpCostTable>,
    prior: Option<(usize, f64, f64)>,
) -> (BTreeMap<String, CoarseCand>, f64) {
    let cfg = params.pair_cfg();
    let levels: Vec<&str> = VERTEBRAE.iter().copied().collect();
    let l_count = levels.len();
    let mut dp: Vec<Vec<f64>> = vec![Vec::new(); l_count];
    let mut back: Vec<Vec<Option<(usize, usize)>>> = vec![Vec::new(); l_count];

    for k in 0..l_count {
        let Some(geom_k) = geoms.get(levels[k]) else {
            continue;
        };
        let Some(cur) = pools.get(levels[k]) else {
            continue;
        };
        if cur.is_empty() {
            continue;
        }
        let unary: Vec<f64> = cur
            .iter()
            .map(|cand| {
                let mut value = cand.score;
                if let Some((img_h, spacing_norm, offset_levels)) = prior {
                    let src_y = geom_k.src_y_norm + offset_levels * spacing_norm;
                    let dev = cand.y / img_h as f64 - src_y;
                    value -= params.frame_prior_w
                        * 0.5
                        * (dev / params.frame_prior_sigma).powi(2);
                }
                value
            })
            .collect();
        let mut dp_k = vec![0.0f64; cur.len()];
        let mut back_k: Vec<Option<(usize, usize)>> = vec![None; cur.len()];
        for (j, cj) in cur.iter().enumerate() {
            let mut best_prev = 0.0f64;
            let mut bp: Option<(usize, usize)> = None;
            for kk in 0..k {
                let Some(geom_kk) = geoms.get(levels[kk]) else {
                    continue;
                };
                let Some(prev) = pools.get(levels[kk]) else {
                    continue;
                };
                if prev.is_empty() || dp[kk].len() != prev.len() {
                    continue;
                }
                let gap = k - kk - 1;
                let skip_pen = params.skip_cost * gap as f64;
                let mut best_v = f64::NEG_INFINITY;
                let mut best_i = 0usize;
                if let Some(tbl) = table {
                    if let Some(matrix) = tbl.costs[k][kk].as_ref() {
                        let base = j * prev.len();
                        for i in 0..prev.len() {
                            let value = dp[kk][i] - matrix[base + i] - skip_pen;
                            if value > best_v {
                                best_v = value;
                                best_i = i;
                            }
                        }
                    }
                } else {
                    for (i, ci) in prev.iter().enumerate() {
                        let cost = pairwise_cost_vals(
                            ci.x,
                            ci.y,
                            ci.lam,
                            ci.phi,
                            cj.x,
                            cj.y,
                            cj.lam,
                            cj.phi,
                            geom_kk.centroid,
                            geom_k.centroid,
                            &cfg,
                        );
                        let value = dp[kk][i] - cost - skip_pen;
                        if value > best_v {
                            best_v = value;
                            best_i = i;
                        }
                    }
                }
                if best_v > best_prev {
                    best_prev = best_v;
                    bp = Some((kk, best_i));
                }
            }
            dp_k[j] = best_prev + unary[j];
            back_k[j] = bp;
        }
        dp[k] = dp_k;
        back[k] = back_k;
    }

    let mut best_total = -1e18f64;
    let mut end: Option<(usize, usize)> = None;
    for k in 0..l_count {
        if dp[k].is_empty() {
            continue;
        }
        let mut best_j = 0usize;
        let mut best_val = dp[k][0];
        for (j, &value) in dp[k].iter().enumerate() {
            if value > best_val {
                best_val = value;
                best_j = j;
            }
        }
        if best_val > best_total {
            best_total = best_val;
            end = Some((k, best_j));
        }
    }

    let mut selected = BTreeMap::new();
    if let Some((mut k, mut j)) = end {
        loop {
            let level = levels[k];
            if let Some(pool) = pools.get(level) {
                if let Some(cand) = pool.get(j) {
                    selected.insert(level.to_string(), cand.clone());
                }
            }
            let Some((prev_k, prev_j)) = back[k][j] else {
                break;
            };
            k = prev_k;
            j = prev_j;
        }
    }
    (selected, best_total)
}

#[cfg(test)]
pub(super) fn dp_select(
    geoms: &BTreeMap<String, LevelGeom>,
    pools: &BTreeMap<String, Vec<CoarseCand>>,
    params: &Params,
) -> BTreeMap<String, CoarseCand> {
    dp_select_core(geoms, pools, params, None, None).0
}

// ---------------------------------------------------------------------------
// Whole-chain level anchoring (multi-hypothesis DP + anatomy cues)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(super) struct ChainFeatures {
    pub(super) n_levels: usize,
    pub(super) unary_mean: f64,
    pub(super) rib_anchor: Option<f64>,
    pub(super) missing_lumbar: usize,
    pub(super) missing_lumbar_visible: usize,
    pub(super) has_l1: bool,
    pub(super) has_l2: bool,
    pub(super) has_l5: bool,
}

#[derive(Debug, Clone)]
pub(super) struct ChainHypothesis {
    pub(super) selected: BTreeMap<String, CoarseCand>,
    #[allow(dead_code)]
    pub(super) dp_total: f64,
    pub(super) dp_offsets: Vec<f64>,
    pub(super) dp_shift_center: f64,
    pub(super) features: ChainFeatures,
    pub(super) anatomy_score: f64,
    pub(super) chain_conf: f64,
    pub(super) rank: usize,
    pub(super) shift_vs_top_levels: i32,
    pub(super) order_idx: usize,
    pub(super) source_prior: bool,
}

fn template_mean_spacing_norm(
    geoms: &BTreeMap<String, LevelGeom>,
    lam0: f64,
    img_h: usize,
) -> f64 {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for pair in ["L1", "L2", "L3", "L4", "L5"].windows(2) {
        if let (Some(a), Some(b)) = (geoms.get(pair[0]), geoms.get(pair[1])) {
            sum += b.centroid[1] - a.centroid[1];
            count += 1;
        }
    }
    if count == 0 || img_h == 0 {
        return 0.0;
    }
    let spacing_px = (sum / count as f64) * lam0;
    spacing_px / img_h as f64
}

fn chain_key(selected: &BTreeMap<String, CoarseCand>) -> Vec<(String, i64, i64)> {
    let mut key: Vec<(String, i64, i64)> = selected
        .iter()
        .map(|(level, cand)| {
            (
                level.clone(),
                (cand.x / 4.0).round() as i64,
                (cand.y / 4.0).round() as i64,
            )
        })
        .collect();
    key.sort();
    key
}

fn extrapolate_level(
    geoms: &BTreeMap<String, LevelGeom>,
    selected: &BTreeMap<String, CoarseCand>,
    target: &str,
) -> Option<(f64, f64, f64, f64)> {
    if let Some(c) = selected.get(target) {
        return Some((c.x, c.y, c.lam, c.phi));
    }
    if selected.is_empty() {
        return None;
    }
    let target_idx = VERTEBRAE.iter().position(|lv| *lv == target)?;
    let mut ref_lv: Option<&String> = None;
    let mut best_dist = usize::MAX;
    for lv in selected.keys() {
        let Some(idx) = VERTEBRAE.iter().position(|x| *x == lv.as_str()) else {
            continue;
        };
        let dist = idx.abs_diff(target_idx);
        let take = match ref_lv {
            None => true,
            Some(cur) => dist < best_dist || (dist == best_dist && lv.as_str() < cur.as_str()),
        };
        if take {
            best_dist = dist;
            ref_lv = Some(lv);
        }
    }
    let ref_lv = ref_lv?;
    let ref_geom = geoms.get(ref_lv.as_str())?;
    let target_geom = geoms.get(target)?;
    let ref_cand = selected.get(ref_lv)?;
    let rx = ref_cand.x;
    let ry = ref_cand.y;
    let rlam = ref_cand.lam;
    let rphi = ref_cand.phi;
    let d = [
        target_geom.centroid[0] - ref_geom.centroid[0],
        target_geom.centroid[1] - ref_geom.centroid[1],
    ];
    let th = rphi.to_radians();
    let (sn, cs) = (th.sin(), th.cos());
    let ex = rlam * (cs * d[0] - sn * d[1]);
    let ey = rlam * (sn * d[0] + cs * d[1]);
    Some((rx + ex, ry + ey, rlam, rphi))
}

fn lateral_energy_at(
    wmag: &[f32],
    w: usize,
    h: usize,
    body_mask: &[bool],
    geom: &LevelGeom,
    x: f64,
    y: f64,
    lam: f64,
    phi: f64,
) -> Option<f64> {
    if w < 2 || h < 2 {
        return None;
    }
    let l_size = geom.linear_size * lam;
    if l_size <= 1e-6 {
        return None;
    }
    let a = (geom.angle_deg + phi).to_radians();
    let (ux, uy) = (a.cos(), a.sin());
    let (vx, vy) = (-uy, ux);
    let max_x = w as f64 - 1.0;
    let max_y = h as f64 - 1.0;
    let mut ok_count = 0usize;
    let mut body_count = 0usize;
    let mut sum = 0.0f64;
    for pi in 0..25usize {
        let p = (-2.1 + 4.2 * pi as f64 / 24.0) * l_size;
        let ap = p.abs();
        if ap <= 0.55 * l_size || ap >= 2.1 * l_size {
            continue;
        }
        for qi in 0..9usize {
            let q = (-0.45 + 0.9 * qi as f64 / 8.0) * l_size;
            let xs = x + p * ux + q * vx;
            let ys = y + p * uy + q * vy;
            if xs < 0.0 || ys < 0.0 || xs >= max_x || ys >= max_y {
                continue;
            }
            ok_count += 1;
            let ix = xs as usize;
            let iy = ys as usize;
            if ix >= w || iy >= h || !body_mask[iy * w + ix] {
                continue;
            }
            body_count += 1;
            sum += bilinear_at(wmag, w, h, xs, ys);
        }
    }
    if ok_count < 10 || body_count < 5 {
        return None;
    }
    Some(sum / body_count as f64)
}

fn compute_chain_features(
    geoms: &BTreeMap<String, LevelGeom>,
    selected: &BTreeMap<String, CoarseCand>,
    wmag: &[f32],
    w: usize,
    h: usize,
    body_mask: &[bool],
    body_dt: &[f32],
) -> ChainFeatures {
    let n_levels = selected.len();
    let unary_mean = if n_levels > 0 {
        selected.values().map(|c| c.score).sum::<f64>() / n_levels as f64
    } else {
        0.0
    };
    let mut rib_anchor = None;
    // A rib/T12 anchor is only meaningful when the chain actually contains L1
    // (and at least three levels). If L1 is missing, extrapolating it upward
    // from lower lumbar levels lands in the thoracic/rib region and creates a
    // spurious high rib contrast that wrongly promotes truncated chains.
    if n_levels >= 3 && selected.contains_key("L1") {
        if let Some((x0, y0, lam0, phi0)) = extrapolate_level(geoms, selected, "L1") {
        if let (Some(l1_geom), Some(l2_geom)) = (geoms.get("L1"), geoms.get("L2")) {
            let le_l1 = lateral_energy_at(wmag, w, h, body_mask, l1_geom, x0, y0, lam0, phi0);
            let d = [
                l2_geom.centroid[0] - l1_geom.centroid[0],
                l2_geom.centroid[1] - l1_geom.centroid[1],
            ];
            let th = phi0.to_radians();
            let (sn, cs) = (th.sin(), th.cos());
            let ex = lam0 * (cs * d[0] - sn * d[1]);
            let ey = lam0 * (sn * d[0] + cs * d[1]);
            let mut above: Vec<Option<f64>> = Vec::new();
            for k in 1..=2 {
                let xt = x0 - k as f64 * ex;
                let yt = y0 - k as f64 * ey;
                if xt >= 0.0 && xt < w as f64 && yt >= 0.0 && yt < h as f64 {
                    above.push(lateral_energy_at(
                        wmag, w, h, body_mask, l1_geom, xt, yt, lam0, phi0,
                    ));
                } else {
                    above.push(None);
                }
            }
            let vals: Vec<f64> = above.into_iter().flatten().collect();
            if let Some(le1) = le_l1 {
                if !vals.is_empty() {
                    let mean_above = vals.iter().sum::<f64>() / vals.len() as f64;
                    rib_anchor = Some(mean_above - le1);
                }
            }
        }
        }
    }
    let mut missing_lumbar = 0usize;
    let mut missing_lumbar_visible = 0usize;
    for lv in ["L1", "L2", "L3", "L4", "L5"] {
        if selected.contains_key(lv) {
            continue;
        }
        missing_lumbar += 1;
        let Some((x, y, lam, _phi)) = extrapolate_level(geoms, selected, lv) else {
            continue;
        };
        let ix = x.round() as i64;
        let iy = y.round() as i64;
        if ix < 0 || iy < 0 || ix >= w as i64 || iy >= h as i64 {
            continue;
        }
        let idx = iy as usize * w + ix as usize;
        if !body_mask[idx] {
            continue;
        }
        if let Some(geom) = geoms.get(lv) {
            if body_dt[idx] as f64 > geom.coarse.rmax * lam * 0.9 {
                missing_lumbar_visible += 1;
            }
        }
    }
    ChainFeatures {
        n_levels,
        unary_mean,
        rib_anchor,
        missing_lumbar,
        missing_lumbar_visible,
        has_l1: selected.contains_key("L1"),
        has_l2: selected.contains_key("L2"),
        has_l5: selected.contains_key("L5"),
    }
}

fn anatomy_chain_score(f: &ChainFeatures) -> f64 {
    let rb = f.rib_anchor.unwrap_or(0.0);
    rb + 0.5 * f.unary_mean
        // Penalize dropping any visible lumbar level (truncated/fragmented
        // chains), while levels genuinely outside the field stay unpenalized.
        - 0.02 * f.missing_lumbar_visible as f64
        + 0.05 * (f.n_levels as f64 / 6.0)
}

// ---------------------------------------------------------------------------
// Multi-hypothesis chain construction and ranking
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(super) fn build_and_rank_chains(
    geoms: &BTreeMap<String, LevelGeom>,
    pools: &BTreeMap<String, Vec<CoarseCand>>,
    legacy_pools: &BTreeMap<String, Vec<CoarseCand>>,
    params: &Params,
    gx: &[f32],
    gy: &[f32],
    w: usize,
    h: usize,
    body_mask: &[bool],
    body_dt: &[f32],
    lam0: f64,
) -> Vec<ChainHypothesis> {
    let spacing_norm = template_mean_spacing_norm(geoms, lam0, h);
    let spacing_px = spacing_norm * h as f64;
    let wmag: Vec<f32> = (0..w * h)
        .map(|i| ((gx[i] as f64).powi(2) + (gy[i] as f64).powi(2)).sqrt() as f32)
        .collect();
    let cost_table = DpCostTable::build(geoms, &pools, &params);
    let offsets: Vec<f64> = (0..11).map(|i| -2.5 + 0.5 * i as f64).collect();
    let mut chains: Vec<ChainHypothesis> = Vec::new();
    let mut key_map: BTreeMap<Vec<(String, i64, i64)>, usize> = BTreeMap::new();
    for off in offsets {
        let (sel, total) = dp_select_core(
            geoms,
            &pools,
            &params,
            Some(&cost_table),
            Some((h, spacing_norm, off)),
        );
        if sel.is_empty() {
            continue;
        }
        let key = chain_key(&sel);
        if let Some(&idx) = key_map.get(&key) {
            chains[idx].dp_offsets.push(off);
        } else {
            let idx = chains.len();
            key_map.insert(key, idx);
            let features =
                compute_chain_features(geoms, &sel, &wmag, w, h, body_mask, body_dt);
            let anatomy_score = anatomy_chain_score(&features);
            chains.push(ChainHypothesis {
                selected: sel,
                dp_total: total,
                dp_offsets: vec![off],
                dp_shift_center: off,
                features,
                anatomy_score,
                chain_conf: 0.0,
                rank: 0,
                shift_vs_top_levels: 0,
                order_idx: idx,
                source_prior: false,
            });
        }
    }
    // Legacy single-chain hypothesis (source prior applied before NMS). Keeps
    // oblique/flexed frames where raw NMS can drop the true upper levels.
    let legacy_table = DpCostTable::build(geoms, &legacy_pools, &params);
    let (legacy_sel, legacy_total) = dp_select_core(
        geoms,
        &legacy_pools,
        &params,
        Some(&legacy_table),
        None,
    );
    if !legacy_sel.is_empty() {
        let key = chain_key(&legacy_sel);
        if let Some(&idx) = key_map.get(&key) {
            chains[idx].source_prior = true;
        } else {
            let features =
                compute_chain_features(geoms, &legacy_sel, &wmag, w, h, body_mask, body_dt);
            let anatomy_score = anatomy_chain_score(&features);
            let idx = chains.len();
            key_map.insert(key, idx);
            chains.push(ChainHypothesis {
                selected: legacy_sel,
                dp_total: legacy_total,
                dp_offsets: vec![0.0],
                dp_shift_center: 0.0,
                features,
                anatomy_score,
                chain_conf: 0.0,
                rank: 0,
                shift_vs_top_levels: 0,
                order_idx: idx,
                source_prior: true,
            });
        }
    }
    for ch in chains.iter_mut() {
        ch.dp_shift_center =
            ch.dp_offsets.iter().sum::<f64>() / ch.dp_offsets.len().max(1) as f64;
    }
    let mut ranked = chains;
    ranked.sort_by(|a, b| {
        b.anatomy_score
            .total_cmp(&a.anatomy_score)
            .then(a.order_idx.cmp(&b.order_idx))
    });
    // Conservative gate for strongly oblique/flexed frames: rib-anchor lateral
    // contrast is unreliable when the lumbar chain is rotated >45 degrees.
    // Keep the source-prior full chain unless anatomy evidence beats it by a
    // clear margin; the resulting low confidence flags human/LLM review.
    const OBLIQUE_PRIOR_MARGIN: f64 = 0.16;
    if let Some(legacy_idx) = ranked.iter().position(|c| {
        c.source_prior
            && c.selected.contains_key("L1")
            && c.selected.contains_key("L2")
            && c.selected.contains_key("L5")
            && c.features.n_levels >= 5
            && c.selected
                .get("L1")
                .map(|cand| cand.phi.abs() > 50.0)
                .unwrap_or(false)
    }) {
        if legacy_idx > 0 {
            let top_score = ranked[0].anatomy_score;
            let legacy_score = ranked[legacy_idx].anatomy_score;
            if top_score > legacy_score && top_score - legacy_score < OBLIQUE_PRIOR_MARGIN {
                let legacy = ranked.remove(legacy_idx);
                ranked.insert(0, legacy);
            }
        }
    }
    let top_s = ranked[0].anatomy_score;
    let exps: Vec<f64> = ranked
        .iter()
        .map(|c| ((c.anatomy_score - top_s) / 0.04).clamp(-50.0, 0.0).exp())
        .collect();
    let z_sum: f64 = exps.iter().sum();
    let top_y = extrapolate_level(geoms, &ranked[0].selected, "L1").map(|p| p.1);
    let mean_y = |sel: &BTreeMap<String, CoarseCand>| -> f64 {
        if sel.is_empty() {
            0.0
        } else {
            sel.values().map(|c| c.y).sum::<f64>() / sel.len() as f64
        }
    };
    let top_my = mean_y(&ranked[0].selected);
    for (i, ch) in ranked.iter_mut().enumerate() {
        ch.rank = i + 1;
        let conf = exps[i] / z_sum;
        let lead_missing = !ch.features.has_l1 || !ch.features.has_l2;
        let mut factor = 1.0;
        if lead_missing {
            factor *= 0.45;
        }
        if ch.features.missing_lumbar >= 2 {
            factor *= 0.70;
        }
        ch.chain_conf = conf * factor;
        let y = extrapolate_level(geoms, &ch.selected, "L1").map(|p| p.1);
        ch.shift_vs_top_levels = if spacing_px > 1e-9 {
            match (y, top_y) {
                (Some(yy), Some(ty)) => ((yy - ty) / spacing_px).round() as i32,
                _ => ((mean_y(&ch.selected) - top_my) / spacing_px).round() as i32,
            }
        } else {
            0
        };
    }
    ranked
}
