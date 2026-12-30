import { closestCenter, pointerWithin, rectIntersection, type ClientRect, type CollisionDetection } from "@dnd-kit/core";

type CollisionArgs = Parameters<CollisionDetection>[0];

function intersectRect(rect: ClientRect, viewport: ClientRect): ClientRect | null {
  const left = Math.max(rect.left, viewport.left);
  const top = Math.max(rect.top, viewport.top);
  const right = Math.min(rect.right, viewport.right);
  const bottom = Math.min(rect.bottom, viewport.bottom);
  if (right <= left || bottom <= top) return null;
  return { left, top, right, bottom, width: right - left, height: bottom - top };
}

function visibleLayoutTargets(args: CollisionArgs): CollisionArgs {
  const viewportRects = new Map<HTMLElement, ClientRect>();
  const droppableRects = new Map(args.droppableRects);
  // 组头只接布局 / 组头的拖动；拖终端 tab 时它若参与碰撞会压过旁边的卡片，路由却不接 → tab 丢不进布局。
  const draggingTab = args.active.data.current?.type === "tab";
  const droppableContainers = args.droppableContainers.filter((container) => {
    const type = container.data.current?.type;
    if (type === "layout-group" && draggingTab) return false;
    // 内容区落点很大，标签的矩形稍微碰到就算相交：只有指针真的在里面才参与，
    // 否则在标签栏里排序会误触发。窄的边缘条重合比例更高，仍优先于它。
    if (type === "pane-reference") {
      const area = args.droppableRects.get(container.id);
      const at = args.pointerCoordinates;
      return Boolean(area && at && at.x >= area.left && at.x < area.right && at.y >= area.top && at.y < area.bottom);
    }
    if (type !== "layout" && type !== "layout-group") return true;
    const viewport = container.node.current?.closest<HTMLElement>("[data-layout-scroll-viewport]");
    // Corner layouts and ordinary pane targets keep their existing behavior.
    if (!viewport) return true;
    let bounds = viewportRects.get(viewport);
    if (!bounds) {
      bounds = viewport.getBoundingClientRect();
      viewportRects.set(viewport, bounds);
    }
    const pointer = args.pointerCoordinates;
    if (pointer && (pointer.x < bounds.left || pointer.x >= bounds.right
      || pointer.y < bounds.top || pointer.y >= bounds.bottom)) return false;
    const rect = args.droppableRects.get(container.id);
    const visible = rect && intersectRect(rect, bounds);
    if (!visible) return false;
    // dnd-kit measures un-clipped bounds, including cards behind fixed tools.
    // Use a separate map so scrolling/measuring never consumes our clipped rects.
    droppableRects.set(container.id, visible);
    return true;
  });
  return { ...args, droppableRects, droppableContainers };
}

/**
 * Layout-strip drags (cards and group chips) resolve by the pointer, because the
 * drop zone (before / merge / after) is also computed from the pointer: the card
 * under the pointer wins, otherwise the card whose centre is nearest the pointer.
 * Tab drags keep rect intersection. Both are restricted to visible layout cards.
 */
export const detectPaneDropCollisions: CollisionDetection = (args) => {
  const visible = visibleLayoutTargets(args);
  const activeType = args.active.data.current?.type;
  if (activeType !== "layout" && activeType !== "layout-group") return rectIntersection(visible);
  const pointer = args.pointerCoordinates;
  if (!pointer) return closestCenter(visible);
  const under = pointerWithin(visible);
  if (under.length > 0) return under;
  const at = { left: pointer.x, right: pointer.x, top: pointer.y, bottom: pointer.y, width: 0, height: 0 };
  return closestCenter({ ...visible, collisionRect: at });
};
