// 同时存活的预览 iframe 数量上限：长对话里滚出视野的先让位，内容仍可随时重建。
export const MAX_LIVE_VISUAL_FRAMES = 6;

interface Slot {
  visible: boolean;
  onChange: (live: boolean) => void;
}

const live = new Map<symbol, Slot>();
const waiting = new Map<symbol, Slot>();

function grant(id: symbol, slot: Slot) {
  waiting.delete(id);
  live.set(id, slot);
  slot.onChange(true);
}

function evict(id: symbol) {
  const slot = live.get(id);
  if (!slot) return;
  live.delete(id);
  if (slot.visible) waiting.set(id, slot);
  slot.onChange(false);
}

/** 进入视野时申请；force = 用户点了「显示」，必要时挤掉最早的一个。 */
export function acquireVisualFrame(id: symbol, onChange: Slot["onChange"], force = false) {
  const slot: Slot = { visible: true, onChange };
  if (live.has(id)) {
    live.set(id, slot);
    return;
  }
  if (live.size >= MAX_LIVE_VISUAL_FRAMES) {
    const hidden = [...live].find(([, other]) => !other.visible)?.[0];
    const victim = hidden ?? (force ? [...live.keys()][0] : undefined);
    if (!victim) {
      waiting.set(id, slot);
      return;
    }
    evict(victim);
  }
  grant(id, slot);
}

function promoteWaiting() {
  const next = [...waiting][0];
  if (next) acquireVisualFrame(next[0], next[1].onChange);
}

/** 离开视野：先留着（滚回来不用重建），有别人要用时才让位。 */
export function hideVisualFrame(id: symbol) {
  waiting.delete(id);
  const slot = live.get(id);
  if (!slot) return;
  slot.visible = false;
  promoteWaiting();
}

export function releaseVisualFrame(id: symbol) {
  waiting.delete(id);
  if (live.delete(id)) promoteWaiting();
}
