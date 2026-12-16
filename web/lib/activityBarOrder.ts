// 左侧图标栏的自定义顺序。只存 id 列表；列表里没有的图标（新增模块、新装插件）
// 跟在它默认顺序里的前一个图标后面，暂时隐藏的图标保留原来的位置。

/** 已存顺序 + 当前可见图标（默认顺序）→ 完整顺序（含隐藏的旧 id）。 */
function fullOrder(saved: readonly string[], defaults: readonly string[]): string[] {
  const order = [...new Set(saved)];
  defaults.forEach((id, index) => {
    if (order.includes(id)) return;
    const previous = index > 0 ? order.indexOf(defaults[index - 1]) : -1;
    order.splice(previous + 1, 0, id);
  });
  return order;
}

export function orderActivityItems(saved: readonly string[], defaults: readonly string[]): string[] {
  const visible = new Set(defaults);
  return fullOrder(saved, defaults).filter((id) => visible.has(id));
}

/** 把 `active` 拖到 `over` 的位置，返回要保存的顺序。 */
export function moveActivityItem(
  saved: readonly string[],
  defaults: readonly string[],
  active: string,
  over: string,
): string[] {
  const order = fullOrder(saved, defaults);
  const from = order.indexOf(active);
  const to = order.indexOf(over);
  if (from < 0 || to < 0 || from === to) return order;
  order.splice(from, 1);
  order.splice(to, 0, active);
  return order;
}
