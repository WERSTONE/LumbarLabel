import { modifierLabel } from '../env';
import { Modal } from './Modal';

function shortcutGroups(mod: string): Array<{ title: string; items: Array<[string, string]> }> {
  return [
  {
    title: '导航与视图',
    items: [
      ['← / →', '上一帧 / 下一帧（空闲时）'],
      ['1 – 6', '选择 L1–L5 / S1'],
      ['H', '显示 / 隐藏已有标注'],
      ['I', '反色显示'],
      ['G', '十字参考线'],
      ['O', '上一帧轮廓（叠加显示）'],
      [`${mod} + F`, '聚焦帧搜索'],
      [`${mod} + K`, '打开命令面板'],
      [`${mod} + 0`, '适合窗口'],
      [`${mod} + 1`, '原始像素 1:1'],
      ['F5', '重新载入当前帧与帧列表'],
    ],
  },
  {
    title: '放置与调整模板',
    items: [
      ['T', '放置当前模板'],
      ['单击', '定位模板中心'],
      ['拖动轮廓', '平移模板'],
      ['拖动 R / S 手柄', '旋转 / 缩放模板'],
      ['R / Shift + R', '旋转 ±1°'],
      ['S / Shift + S', '缩放 ±1%'],
      [', / .', '旋转 -1° / +1°'],
      ['[ / ] 或 - / =', '缩小 / 放大 1%'],
      ['方向键', '微调位置 1 px（Shift 为 10 px）'],
      ['F', '翻转方向箭头'],
      ['A', '应用边缘贴合建议（不自动保存）'],
      ['Enter / Shift + Enter', '保存为已确认 / 确认并跳到下一帧'],
      ['Esc', '取消当前放置或调整'],
    ],
  },
  {
    title: '模板创建与编辑',
    items: [
      ['单击', '添加轮廓顶点；点击起点 / 双击 / Enter 闭合'],
      [`Backspace / ${mod}+Z`, '删除轮廓最后一个顶点'],
      ['拖动顶点', '调整轮廓；Alt + 点击边插入、Alt + 点击顶点删除'],
      ['Tab / X', '切换上终板短弧 / 长弧'],
      ['F', '翻转模板方向'],
      ['Enter', '保存模板（选好上终板后）'],
      ['Esc', '返回调整 / 取消模板编辑'],
    ],
  },
  {
    title: '标注管理',
    items: [
      ['E / 双击', '编辑选中的标注'],
      ['Delete / Backspace', '删除选中的标注或缺失'],
      ['M', '标记 / 修改当前椎体缺失'],
      [`${mod} + S`, '保存当前调整为草稿'],
      [`${mod} + Z`, '撤销上次修改（模板轮廓编辑时删除最后顶点）'],
      [`${mod} + Shift + Z / ${mod} + Y`, '重做上次撤销'],
      ['F1', '打开 / 关闭快捷键帮助'],
      [`${mod} + ,`, '打开设置'],
    ],
  },
  ];
}

export function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  const GROUPS = shortcutGroups(modifierLabel());
  return (
    <Modal title="快捷键" onClose={onClose} width={460} className="shortcuts-modal">
      <div className="shortcuts-body">
        {GROUPS.map((group) => (
          <section key={group.title} className="shortcut-group">
            <h3 className="shortcut-group-title">{group.title}</h3>
            <dl className="shortcut-list">
              {group.items.map(([key, description]) => (
                <div key={key} className="shortcut-row">
                  <dt>
                    <kbd>{key}</kbd>
                  </dt>
                  <dd>{description}</dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </div>
    </Modal>
  );
}
