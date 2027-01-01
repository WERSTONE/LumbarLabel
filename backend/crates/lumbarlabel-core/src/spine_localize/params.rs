//! Localization parameters and pairwise cost configuration.

// ---------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(super) struct Params {
    pub(super) sigma0: f64,
    pub(super) clahe_clip: f64,
    pub(super) clahe_grid: usize,
    pub(super) mref_pct: f64,
    pub(super) mref_scale: f64,
    pub(super) lam_factors: [f64; 4],
    pub(super) phi_lo: i32,
    pub(super) phi_hi: i32,
    pub(super) phi_step: i32,
    pub(super) dt_factor: f64,
    pub(super) local_radius: usize,
    pub(super) max_per_map: usize,
    pub(super) topk: usize,
    pub(super) nms_radius_rel: f64,
    pub(super) max_per_cluster: usize,
    pub(super) phi_sep: f64,
    pub(super) lam_sep: f64,
    pub(super) endplate_k: f64,
    pub(super) frame_prior_w: f64,
    pub(super) frame_prior_sigma: f64,
    // pair / DP
    pub(super) w_pair: f64,
    pub(super) w_pos: f64,
    pub(super) sigma_pos_rel: f64,
    pub(super) sigma_pos_min: f64,
    pub(super) w_lam: f64,
    pub(super) sigma_lam: f64,
    pub(super) w_phi: f64,
    pub(super) sigma_phi: f64,
    pub(super) skip_cost: f64,
    // refine
    pub(super) refine_pos_rad_coarse: f64,
    pub(super) refine_phi_rad: f64,
    pub(super) refine_lam_rel: f64,
    pub(super) joint_passes: usize,
    pub(super) refine_w_pair: f64,
    pub(super) powell_xtol: f64,
    pub(super) powell_ftol: f64,
    pub(super) powell_maxiter: usize,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            sigma0: 3.0,
            clahe_clip: 2.0,
            clahe_grid: 8,
            mref_pct: 80.0,
            mref_scale: 0.5,
            lam_factors: [0.85, 0.95, 1.05, 1.15],
            phi_lo: -75,
            phi_hi: 75,
            phi_step: 15,
            dt_factor: 1.5,
            local_radius: 5,
            max_per_map: 25,
            topk: 400,
            nms_radius_rel: 36.0,
            max_per_cluster: 3,
            phi_sep: 20.0,
            lam_sep: 0.10,
            endplate_k: 1.0,
            frame_prior_w: 0.25,
            frame_prior_sigma: 0.10,
            w_pair: 0.25,
            w_pos: 1.0,
            sigma_pos_rel: 0.10,
            sigma_pos_min: 4.0,
            w_lam: 0.3,
            sigma_lam: 0.10,
            w_phi: 0.15,
            sigma_phi: 15.0,
            skip_cost: 0.40,
            refine_pos_rad_coarse: 3.0,
            refine_phi_rad: 18.0,
            refine_lam_rel: 0.12,
            joint_passes: 2,
            refine_w_pair: 0.20,
            powell_xtol: 0.02,
            powell_ftol: 1e-5,
            powell_maxiter: 160,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PairCfg {
    pub(super) w_pair: f64,
    pub(super) w_pos: f64,
    pub(super) sigma_pos_rel: f64,
    pub(super) sigma_pos_min: f64,
    pub(super) w_lam: f64,
    pub(super) sigma_lam: f64,
    pub(super) w_phi: f64,
    pub(super) sigma_phi: f64,
}

impl Params {
    pub(super) fn pair_cfg(&self) -> PairCfg {
        PairCfg {
            w_pair: self.w_pair,
            w_pos: self.w_pos,
            sigma_pos_rel: self.sigma_pos_rel,
            sigma_pos_min: self.sigma_pos_min,
            w_lam: self.w_lam,
            sigma_lam: self.sigma_lam,
            w_phi: self.w_phi,
            sigma_phi: self.sigma_phi,
        }
    }

    pub(super) fn refine_pair_cfg(&self) -> PairCfg {
        let mut cfg = self.pair_cfg();
        cfg.w_pair = self.refine_w_pair;
        cfg
    }
}
