import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import {
  Background,
  BackgroundVariant,
  MiniMap,
  ReactFlow,
  SelectionMode,
  useOnViewportChange,
  useReactFlow,
  type Node,
  type NodeChange,
  type NodeTypes,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import "../workbench.css";
import { useTranslation } from "react-i18next";
import { ContextMenu, ContextMenuTrigger } from "@/components/ui/context-menu";
import { cardSize, childSlot, nextFarMode, translate, type XY } from "@/lib/workbench/canvasLayout";
import type { CanvasSearchResult } from "@/lib/workbench/canvasSearch";
import { commonZone, moveZone, rebindAfterMove, resizeZone, zoneAt, type CanvasSheet } from "@/lib/workbench/canvasBook";
import type { TaskThread } from "@/types/workbench";
import { TaskCardNode } from "./TaskCardNode";
import { ZoneNode } from "./ZoneNode";
import { WorkerNode } from "./WorkerNode";
import { FrameNode } from "./FrameNode";
import { buildGraph, FRAME_PREFIX, ZONE_PREFIX, type FrameHandlers } from "./buildGraph";
import { CanvasToolbar, type CanvasTool } from "./CanvasToolbar";
import { CanvasContextMenu, type CanvasMenuHandlers, type MenuTarget, type NewTaskOptions } from "./CanvasContextMenu";
import { SelectionToolbar } from "./SelectionToolbar";
import type { CanvasActions } from "./useCanvasActions";
import type { CanvasModel } from "./useCanvasModel";
import { AUTO_FIT_PADDING, useAutoFit } from "./useAutoFit";
import { useAutoTidy } from "./useAutoTidy";
import { useZoningVersion } from "./layoutZoning";
import { useCanvasLinks } from "./useCanvasLinks";
import { LinkContextMenu, LinkKindPopover } from "./LinkControls";
import { stateColor } from "../stateStyle";

const NODE_TYPES: NodeTypes = { task: TaskCardNode, zone: ZoneNode, worker: WorkerNode, frame: FrameNode };
const FLY_ZOOM = 0.9;

type ForwardedHandlers = Omit<CanvasMenuHandlers, "onNewTask" | "onNewZone" | "onEditZone" | "onGrouped" | "onTidy" | "onFit" | "onOpenDetail">;

export interface WorkbenchCanvasProps extends ForwardedHandlers {
  /** 全部可见任务（菜单候选用）；画布上画的是 model.threads */
  allThreads: readonly TaskThread[];
  model: CanvasModel;
  actions: CanvasActions;
  now: number;
  /** 搜索命中；null = 没在搜索 */
  /** 搜索命中（卡片 / 区域 / 区域框）；null = 没在搜索 */
  matches: CanvasSearchResult | null;
  selectedTaskId: string | null;
  onSelectTask: (taskId: string | null) => void;
  /** 飞到某张卡（nonce 变化即触发） */
  flyTo: { taskId: string; nonce: number } | null;
  onNewTask: (options: NewTaskOptions) => void;
  /**
   * 相机不读也不写画布存档：每次挂载都 fitView。右侧面板用——首页存下的相机是按宽画布算的平移，
   * 搬到窄面板里卡片会整体落在可见区外；面板里挪相机也不该改掉首页的相机。
   */
  ephemeralViewport?: boolean;
}

function frameIdOf(nodeId: string): string | null {
  return nodeId.startsWith(FRAME_PREFIX) ? nodeId.slice(FRAME_PREFIX.length) : null;
}

/** 任务画布（docs/118 §7.1）。位置只是视图状态，任务数据来自后端。 */
export function WorkbenchCanvas(props: WorkbenchCanvasProps) {
  const { t } = useTranslation("workbench");
  const flow = useReactFlow();
  const { model, actions } = props;
  const threads = model.threads;
  const sheet = model.sheet;
  const [tool, setTool] = useState<CanvasTool>("select");
  const savedViewport = props.ephemeralViewport ? null : model.viewport;
  const [far, setFar] = useState(() => (savedViewport ? nextFarMode(false, savedViewport.zoom) : false));
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const [menuTarget, setMenuTarget] = useState<MenuTarget | null>(null);
  const [editingZoneId, setEditingZoneId] = useState<string | null>(null);
  const [dropZoneId, setDropZoneId] = useState<string | null>(null);
  const [minimap, setMinimap] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);
  // 拖动 / 拉伸期间：开始时的画布、最新的画布（回调里 props 可能还没刷新）、挪过的卡
  const dragBase = useRef<CanvasSheet | null>(null);
  const resizeBase = useRef<CanvasSheet | null>(null);
  const latest = useRef(sheet);
  latest.current = sheet;
  const movedCards = useRef(new Set<string>());
  const byId = useMemo(() => new Map(threads.map((thread) => [thread.id, thread])), [threads]);
  const links = useCanvasLinks({ flow, containerRef, byId });

  useOnViewportChange({
    onChange: (viewport) => setFar((current) => nextFarMode(current, viewport.zoom)),
  });

  const markDoneOne = useCallback((thread: TaskThread) => props.onMarkDone([thread]), [props]);
  // 平行任务不给 at：建好后按工作空间归进同一个区域（placeMissing / 自动整理）
  const onNewTaskProp = props.onNewTask;
  const newTaskInWorkspace = useCallback((sample: TaskThread) => onNewTaskProp({ sameWorkspaceAs: sample }), [onNewTaskProp]);

  const frameHandlers = useMemo<FrameHandlers>(
    () => ({
      onRename: (zoneId, name) => actions.renameZone(zoneId, name),
      onEditDone: () => setEditingZoneId(null),
      onResizeStart: () => {
        resizeBase.current = latest.current;
      },
      onResizeEnd: () => {
        const before = resizeBase.current;
        resizeBase.current = null;
        if (before && before !== latest.current) model.commitSheet(before, latest.current);
      },
    }),
    [actions, model, t],
  );

  const zoningVersion = useZoningVersion();
  const graph = useMemo(
    () =>
      buildGraph(threads, {
        positions: sheet.positions,
        selected,
        far,
        now: props.now,
        matches: props.matches,
        flashing: model.flashing,
        followsLabel: t("followsLabel"),
        linkLabels: { flow: t("links.kind.flow"), parent: t("links.kind.parent"), related: t("links.kind.related") },
        selectedLinkId: links.selectedLinkId,
        onMarkDone: markDoneOne,
        onNewTaskInZone: newTaskInWorkspace,
        frames: { zones: sheet.zones, bindings: sheet.bindings, editingZoneId, dropZoneId, handlers: frameHandlers },
      }),
    // zoningVersion：按布局分区时窗格变了，区域要跟着重算
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [threads, sheet, model.flashing, selected, far, props.now, props.matches, t, markDoneOne, editingZoneId, dropZoneId, frameHandlers, newTaskInWorkspace, links.selectedLinkId, zoningVersion],
  );

  // 选中的卡跟随外部（详情面板 / 飞到）同步；只在外部选中变化时同步，不随框选回写。
  const externalSelected = props.selectedTaskId;
  // 卡片被筛掉 / 切走画布 / 归档后，React Flow 不会再发取消选中：自己清掉，否则看着选了一张、实际算多张。
  useEffect(() => {
    setSelected((current) => {
      const kept = [...current].filter((id) => byId.has(id));
      return kept.length === current.size ? current : new Set(kept);
    });
  }, [byId]);

  useEffect(() => {
    if (!externalSelected) return;
    setSelected((current) => (current.has(externalSelected) ? current : new Set([externalSelected])));
  }, [externalSelected]);

  const flyToTask = useCallback(
    (taskId: string) => {
      const at = sheet.positions[taskId];
      const thread = byId.get(taskId);
      if (!at || !thread) return;
      const size = cardSize(thread);
      void flow.setCenter(at.x + size.width / 2, at.y + size.height / 2, {
        zoom: Math.max(flow.getZoom(), FLY_ZOOM),
        duration: 300,
      });
      model.flash(taskId);
    },
    [byId, flow, model, sheet.positions],
  );

  // nonce 变化才飞（同一张卡可以反复飞）。
  const flyRef = useRef(flyToTask);
  flyRef.current = flyToTask;
  const flyNonce = props.flyTo?.nonce;
  const flyTaskId = props.flyTo?.taskId;
  useEffect(() => {
    if (flyTaskId) flyRef.current(flyTaskId);
  }, [flyNonce, flyTaskId]);

  const onNodesChange = useCallback(
    (changes: NodeChange[]) => {
      let next = latest.current;
      const selectChanges: { id: string; selected: boolean }[] = [];
      for (const change of changes) {
        if (change.type === "position" && change.position) {
          const frameId = frameIdOf(change.id);
          if (frameId) {
            if (change.dragging === undefined) {
              // NodeResizer 从左 / 上边拉：只挪框本身
              const { x, y } = change.position;
              next = { ...next, zones: next.zones.map((zone) => (zone.id === frameId ? { ...zone, x, y } : zone)) };
            } else {
              const base = dragBase.current ?? next;
              const origin = base.zones.find((zone) => zone.id === frameId);
              if (origin) {
                next = moveZone(base, frameId, { x: change.position.x - origin.x, y: change.position.y - origin.y });
              }
            }
          } else if (change.id.startsWith(ZONE_PREFIX)) {
            const zoneNode = graph.nodes.find((node) => node.id === change.id);
            const members = graph.zoneMembers.get(change.id.slice(ZONE_PREFIX.length)) ?? [];
            if (zoneNode) {
              next = {
                ...next,
                positions: translate(next.positions, members, {
                  x: change.position.x - zoneNode.position.x,
                  y: change.position.y - zoneNode.position.y,
                }),
              };
            }
          } else if (byId.has(change.id)) {
            next = { ...next, positions: { ...next.positions, [change.id]: change.position } };
            movedCards.current.add(change.id);
          }
        } else if (change.type === "dimensions" && change.dimensions && change.resizing) {
          const frameId = frameIdOf(change.id);
          const zone = frameId ? next.zones.find((item) => item.id === frameId) : null;
          if (frameId && zone) next = resizeZone(next, frameId, { x: zone.x, y: zone.y, ...change.dimensions });
        } else if (change.type === "select" && byId.has(change.id)) {
          selectChanges.push({ id: change.id, selected: change.selected });
        }
      }
      if (next !== latest.current) {
        latest.current = next;
        model.setSheet(next);
      }
      if (selectChanges.length > 0) {
        // 一次点击可能连发两批变化，必须在最新值上改，不能用闭包里的旧选中
        setSelected((current) => {
          const next = new Set(current);
          for (const change of selectChanges) {
            if (change.selected) next.add(change.id);
            else next.delete(change.id);
          }
          return next;
        });
        // 详情面板跟着选中走：框选 / Shift 多选时显示最后选中的那张。
        const added = selectChanges.filter((change) => change.selected).map((change) => change.id);
        const last = added[added.length - 1];
        if (last && last !== props.selectedTaskId) props.onSelectTask(last);
      }
      // 拖卡时高亮放下会绑定的区域框
      const first = movedCards.current.values().next().value as string | undefined;
      if (first && dragBase.current && model.autoBind) {
        const at = next.positions[first];
        const size = model.sizeOf(first);
        const hit = at ? zoneAt(next.zones, { x: at.x + size.width / 2, y: at.y + size.height / 2 }) : null;
        setDropZoneId(hit?.id ?? null);
      }
    },
    [byId, graph, model, props.selectedTaskId, props.onSelectTask],
  );

  const onDragStart = useCallback(() => {
    dragBase.current = latest.current;
    movedCards.current = new Set();
  }, []);

  const onDragStop = useCallback(() => {
    const before = dragBase.current;
    dragBase.current = null;
    setDropZoneId(null);
    if (!before) return;
    const moved = [...movedCards.current];
    movedCards.current = new Set();
    let after = latest.current;
    if (after === before) return;
    if (moved.length > 0) after = rebindAfterMove(after, moved, model.autoBind, model.sizeOf);
    // 手动拖了卡 = 想自己摆：关掉自动整理，否则下一次任务变化会把它拽回去。
    if (moved.length > 0 && model.autoTidy) model.setAutoTidy(false);
    model.commitSheet(before, after);
  }, [model]);

  const fit = useCallback(() => void flow.fitView({ padding: 0.15, duration: 250 }), [flow]);

  const { tidy, setAutoTidy, setZoneBy } = useAutoTidy({ model, actions, flow, threads, containerRef, dragBase, zoningVersion });

  // 自动适应：只看影响「铺满」的部分（卡片 / 区域的 id、位置、尺寸），选中、远景、闪烁等不触发。
  const autoFitKey = useMemo(
    () =>
      graph.nodes
        .map((node) => {
          const width = node.width ?? node.style?.width ?? "";
          const height = node.height ?? node.style?.height ?? "";
          return `${node.id}:${Math.round(node.position.x)},${Math.round(node.position.y)}:${width}x${height}`;
        })
        .join(";"),
    [graph.nodes],
  );
  const autoFitBusy = useCallback(() => dragBase.current !== null || resizeBase.current !== null, []);
  useAutoFit({ enabled: model.autoFit, flow, containerRef, contentKey: autoFitKey, isBusy: autoFitBusy });
  // 用户自己缩放 / 拖动画布：想自己看某处，关掉自动适应（程序触发的 fitView / 飞到卡片 event 为 null，不算）。
  const stopAutoFit = useCallback(() => {
    if (model.autoFit) model.setAutoFit(false);
  }, [model]);

  const viewCenter = useCallback((): XY => {
    const rect = containerRef.current?.getBoundingClientRect();
    if (!rect) return { x: 0, y: 0 };
    return flow.screenToFlowPosition({ x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 });
  }, [flow]);

  const newZone = useCallback((at: XY) => setEditingZoneId(actions.newZone(at)), [actions]);

  const selectedThreads = useMemo(
    () => [...selected].map((id) => byId.get(id)).filter((thread): thread is TaskThread => Boolean(thread)),
    [selected, byId],
  );

  const groupSelected = () => {
    if (selectedThreads.length === 0) return;
    const zoneId = actions.group(selectedThreads.map((thread) => thread.id));
    if (zoneId) setEditingZoneId(zoneId);
  };

  const ungroupSelected = () => {
    const shared = commonZone(sheet, selectedThreads.map((thread) => thread.id));
    if (shared) actions.ungroup(shared);
  };

  const newTaskBelow = useCallback(
    (options: NewTaskOptions) => {
      if (options.parent) {
        const siblings = options.parent.relations.children.map((id) => byId.get(id)).filter((x): x is TaskThread => Boolean(x));
        props.onNewTask({ parent: options.parent, at: childSlot(options.parent, siblings, sheet.positions) ?? undefined });
      } else {
        props.onNewTask(options);
      }
    },
    [byId, sheet.positions, props],
  );

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const target = event.target as HTMLElement;
    if (target.closest("input,textarea,[contenteditable=true]") || links.onKeyDown(event)) return;
    const mod = event.metaKey || event.ctrlKey;
    const key = event.key.toLowerCase();
    if (mod && key === "a") {
      event.preventDefault();
      setSelected(new Set(threads.map((thread) => thread.id)));
    } else if (mod && key === "g") {
      event.preventDefault();
      if (event.shiftKey) ungroupSelected();
      else groupSelected();
    } else if (mod) {
      return;
    } else if (event.key === "0") {
      fit();
    } else if (key === "v") {
      setTool("select");
    } else if (key === "h") {
      setTool("hand");
    } else if (key === "m") {
      setMinimap((value) => !value);
    } else if (event.key === "?") {
      setHelpOpen((value) => !value);
    } else if (key === "n") {
      event.preventDefault();
      props.onNewTask({});
    } else if (event.key === "Escape") {
      setSelected(new Set());
      setHelpOpen(false);
      props.onSelectTask(null);
    }
  };

  return (
    <ContextMenu onOpenChange={(open) => !open && (setMenuTarget(null), links.closeMenu())}>
      <ContextMenuTrigger asChild>
        <div
          ref={containerRef}
          className="workbench-canvas relative h-full w-full outline-none"
          data-testid="workbench-canvas"
          data-tool={tool}
          tabIndex={0}
          onKeyDown={onKeyDown}
        >
          <ReactFlow
            nodes={graph.nodes}
            edges={graph.edges}
            nodeTypes={NODE_TYPES}
            onNodesChange={onNodesChange}
            onNodeDragStart={onDragStart}
            onNodeDragStop={onDragStop}
            onSelectionDragStart={onDragStart}
            onSelectionDragStop={onDragStop}
            onNodeClick={(_event: unknown, node: Node) => {
              if (byId.has(node.id)) props.onSelectTask(node.id);
            }}
            onNodeDoubleClick={(_event: unknown, node: Node) => {
              const thread = byId.get(node.id);
              if (thread) props.onTakeMeThere(thread);
            }}
            onPaneClick={() => {
              links.clear();
              props.onSelectTask(null);
            }}
            onNodeContextMenu={(event, node) => {
              links.closeMenu();
              const frameId = frameIdOf(node.id);
              if (frameId) {
                setMenuTarget({ kind: "zone", zoneId: frameId, at: flow.screenToFlowPosition({ x: event.clientX, y: event.clientY }) });
                return;
              }
              if (node.id.startsWith(ZONE_PREFIX)) {
                const sample = byId.get(graph.zoneMembers.get(node.id.slice(ZONE_PREFIX.length))?.[0] ?? "");
                return setMenuTarget(sample ? { kind: "workspace", thread: sample } : null);
              }
              const thread = byId.get(node.id);
              if (!thread) return setMenuTarget(null);
              const multi = selected.has(node.id) && selectedThreads.length > 1;
              setMenuTarget(multi ? { kind: "selection", threads: selectedThreads } : { kind: "card", thread });
            }}
            onSelectionContextMenu={(_event, nodes) => {
              links.closeMenu();
              const picked = nodes.map((node) => byId.get(node.id)).filter((x): x is TaskThread => Boolean(x));
              setMenuTarget(picked.length > 1 ? { kind: "selection", threads: picked } : picked[0] ? { kind: "card", thread: picked[0] } : null);
            }}
            onPaneContextMenu={(event) => {
              links.closeMenu();
              setMenuTarget({ kind: "pane", at: flow.screenToFlowPosition({ x: event.clientX, y: event.clientY }) });
            }}
            onMoveStart={(event) => {
              if (event) stopAutoFit();
            }}
            onMoveEnd={(_event, viewport) => {
              if (!props.ephemeralViewport) model.setViewport(viewport);
            }}
            defaultViewport={savedViewport ?? undefined}
            fitView={!savedViewport || model.autoFit}
            fitViewOptions={{ padding: model.autoFit ? AUTO_FIT_PADDING : 0.15 }}
            minZoom={0.15}
            maxZoom={2}
            selectionOnDrag={tool === "select"}
            selectionMode={SelectionMode.Partial}
            panOnDrag={tool === "hand" ? true : [1]}
            zoomOnScroll
            zoomOnDoubleClick={false}
            {...links.flowProps}
            deleteKeyCode={null}
            multiSelectionKeyCode={["Meta", "Control", "Shift"]}
            proOptions={{ hideAttribution: true }}
          >
            <Background variant={BackgroundVariant.Dots} gap={22} size={1} color="var(--app-border)" />
            {minimap && (
              <MiniMap
                position="bottom-left"
                pannable
                zoomable
                ariaLabel={t("toolbar.minimap")}
                data-testid="workbench-minimap"
                bgColor="var(--app-panel-bg)"
                maskColor="color-mix(in srgb, var(--app-bg-deep) 70%, transparent)"
                nodeColor={(node) => {
                  const thread = byId.get(node.id);
                  return thread ? stateColor(thread.state, thread.needsYou?.kind ?? null) : "transparent";
                }}
              />
            )}
            <SelectionToolbar
              threads={selectedThreads}
              sheet={sheet}
              sheets={model.book.sheets}
              actions={actions}
              onGrouped={setEditingZoneId}
              onMakeParent={props.onMakeParent}
              onMarkDone={props.onMarkDone}
            />
          </ReactFlow>
          <CanvasToolbar
            tool={tool}
            onToolChange={setTool}
            onNewTask={() => props.onNewTask({})}
            onNewZone={() => newZone(viewCenter())}
            onTidy={tidy}
            autoBind={model.autoBind}
            onAutoBindChange={model.setAutoBind}
            autoTidy={model.autoTidy}
            onAutoTidyChange={setAutoTidy}
            autoFit={model.autoFit}
            onAutoFitChange={model.setAutoFit}
            onManualZoom={stopAutoFit}
            zoneBy={model.zoneBy}
            onZoneByChange={setZoneBy}
            minimap={minimap}
            onMinimapChange={setMinimap}
            helpOpen={helpOpen}
            onHelpOpenChange={setHelpOpen}
          />
          {links.pending && <LinkKindPopover pending={links.pending} onPick={(kind) => void links.create(kind)} onCancel={links.clear} />}
        </div>
      </ContextMenuTrigger>
      {links.menuLink ? (
        <LinkContextMenu link={links.menuLink} onDelete={(id) => void links.remove(id)} onChangeKind={(id, kind) => void links.changeKind(id, kind)} />
      ) : (
        <CanvasContextMenu
          target={menuTarget}
          threads={props.allThreads}
          sheet={sheet}
          sheets={model.book.sheets}
          actions={actions}
          onNewTask={newTaskBelow}
          onNewZone={newZone}
          onEditZone={setEditingZoneId}
          onGrouped={setEditingZoneId}
          onTidy={tidy}
          onFit={fit}
          onTakeMeThere={props.onTakeMeThere}
          onPopOut={props.onPopOut}
          onOpenDetail={(thread) => props.onSelectTask(thread.id)}
          onSetParent={props.onSetParent}
          onMarkDone={props.onMarkDone}
          onReopen={props.onReopen}
          onArchive={props.onArchive}
          onRefreshDigest={props.onRefreshDigest}
          onDelete={props.onDelete}
          onMakeParent={props.onMakeParent}
          onSnooze={props.onSnooze}
          onSplitSession={props.onSplitSession}
          onMoveSession={props.onMoveSession}
        />
      )}
    </ContextMenu>
  );
}
