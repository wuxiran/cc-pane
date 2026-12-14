import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import {
  Background,
  BackgroundVariant,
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
import { cardSize, nextFarMode, tidyLayout, translate, childSlot, type XY } from "@/lib/workbench/canvasLayout";
import type { TaskThread } from "@/types/workbench";
import { TaskCardNode } from "./TaskCardNode";
import { ZoneNode } from "./ZoneNode";
import { WorkerNode } from "./WorkerNode";
import { buildGraph, ZONE_PREFIX } from "./buildGraph";
import { CanvasToolbar, type CanvasTool } from "./CanvasToolbar";
import { CanvasContextMenu, type MenuTarget } from "./CanvasContextMenu";
import type { CanvasModel } from "./useCanvasModel";

const NODE_TYPES: NodeTypes = { task: TaskCardNode, zone: ZoneNode, worker: WorkerNode };
const FLY_ZOOM = 0.9;

export interface WorkbenchCanvasProps {
  threads: readonly TaskThread[];
  model: CanvasModel;
  now: number;
  /** 搜索命中；null = 没在搜索 */
  matches: ReadonlySet<string> | null;
  selectedTaskId: string | null;
  onSelectTask: (taskId: string | null) => void;
  /** 飞到某张卡（nonce 变化即触发） */
  flyTo: { taskId: string; nonce: number } | null;
  onNewTask: (options: { at?: XY; parent?: TaskThread }) => void;
  onTakeMeThere: (thread: TaskThread) => void;
  onSetParent: (thread: TaskThread, parentId: string | null) => void;
  onMarkDone: (threads: TaskThread[]) => void;
  onReopen: (thread: TaskThread) => void;
  onArchive: (thread: TaskThread) => void;
  onRefreshDigest: (thread: TaskThread) => void;
  onDelete: (thread: TaskThread) => void;
  onMakeParent: (threads: TaskThread[]) => void;
}

/** 任务画布（docs/118 §7.1）。位置只是视图状态，任务数据来自后端。 */
export function WorkbenchCanvas(props: WorkbenchCanvasProps) {
  const { t } = useTranslation("workbench");
  const flow = useReactFlow();
  const { threads, model } = props;
  const [tool, setTool] = useState<CanvasTool>("select");
  const [far, setFar] = useState(() => (model.viewport ? nextFarMode(false, model.viewport.zoom) : false));
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const [menuTarget, setMenuTarget] = useState<MenuTarget | null>(null);
  const dragStart = useRef<Record<string, XY> | null>(null);
  const byId = useMemo(() => new Map(threads.map((thread) => [thread.id, thread])), [threads]);

  useOnViewportChange({
    onChange: (viewport) => setFar((current) => nextFarMode(current, viewport.zoom)),
  });

  const markDoneOne = useCallback((thread: TaskThread) => props.onMarkDone([thread]), [props]);

  const graph = useMemo(
    () =>
      buildGraph(threads, {
        positions: model.positions,
        selected,
        far,
        now: props.now,
        matches: props.matches,
        flashing: model.flashing,
        followsLabel: t("followsLabel"),
        onMarkDone: markDoneOne,
      }),
    [threads, model.positions, model.flashing, selected, far, props.now, props.matches, t, markDoneOne],
  );

  // 选中的卡跟随外部（详情面板 / 飞到）同步；只在外部选中变化时同步，不随框选回写。
  const externalSelected = props.selectedTaskId;
  useEffect(() => {
    if (!externalSelected) return;
    setSelected((current) => (current.has(externalSelected) ? current : new Set([externalSelected])));
  }, [externalSelected]);

  const flyToTask = useCallback(
    (taskId: string) => {
      const at = model.positions[taskId];
      const thread = byId.get(taskId);
      if (!at || !thread) return;
      const size = cardSize(thread);
      void flow.setCenter(at.x + size.width / 2, at.y + size.height / 2, {
        zoom: Math.max(flow.getZoom(), FLY_ZOOM),
        duration: 300,
      });
      model.flash(taskId);
    },
    [byId, flow, model],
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
      let positions = model.positions;
      let moved = false;
      let nextSelected: Set<string> | null = null;
      for (const change of changes) {
        if (change.type === "position" && change.position) {
          if (change.id.startsWith(ZONE_PREFIX)) {
            const zoneNode = graph.nodes.find((node) => node.id === change.id);
            const members = graph.zoneMembers.get(change.id.slice(ZONE_PREFIX.length)) ?? [];
            if (zoneNode) {
              positions = translate(positions, members, {
                x: change.position.x - zoneNode.position.x,
                y: change.position.y - zoneNode.position.y,
              });
              moved = true;
            }
          } else if (byId.has(change.id)) {
            positions = { ...positions, [change.id]: change.position };
            moved = true;
          }
        } else if (change.type === "select" && byId.has(change.id)) {
          nextSelected ??= new Set(selected);
          if (change.selected) nextSelected.add(change.id);
          else nextSelected.delete(change.id);
        }
      }
      if (moved) model.setPositions(positions);
      if (nextSelected) setSelected(nextSelected);
    },
    [byId, graph, model, selected],
  );

  const onDragStart = useCallback(() => {
    dragStart.current = model.positions;
  }, [model.positions]);

  const onDragStop = useCallback(() => {
    const before = dragStart.current;
    dragStart.current = null;
    if (!before || before === model.positions) return;
    model.commitPositions(before, model.positions);
  }, [model]);

  const tidy = useCallback(() => {
    model.commitPositions(model.positions, tidyLayout(threads));
    window.setTimeout(() => void flow.fitView({ padding: 0.15, duration: 250 }), 50);
  }, [flow, model, threads]);

  const onNodeClick = useCallback(
    (_event: unknown, node: Node) => {
      if (byId.has(node.id)) props.onSelectTask(node.id);
    },
    [byId, props],
  );

  const onNodeDoubleClick = useCallback(
    (_event: unknown, node: Node) => {
      const thread = byId.get(node.id);
      if (thread) props.onTakeMeThere(thread);
    },
    [byId, props],
  );

  const newTaskBelow = useCallback(
    (options: { at?: XY; parent?: TaskThread }) => {
      if (options.parent) {
        const siblings = options.parent.relations.children.map((id) => byId.get(id)).filter((x): x is TaskThread => Boolean(x));
        props.onNewTask({ parent: options.parent, at: childSlot(options.parent, siblings, model.positions) ?? undefined });
      } else {
        props.onNewTask(options);
      }
    },
    [byId, model.positions, props],
  );

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const target = event.target as HTMLElement;
    if (target.closest("input,textarea,[contenteditable=true]")) return;
    const mod = event.metaKey || event.ctrlKey;
    if (mod && event.key.toLowerCase() === "z") {
      event.preventDefault();
      if (event.shiftKey) model.history.redo();
      else model.history.undo();
    } else if (mod && event.key.toLowerCase() === "a") {
      event.preventDefault();
      setSelected(new Set(threads.map((thread) => thread.id)));
    } else if (!mod && event.key === "0") {
      void flow.fitView({ padding: 0.15, duration: 250 });
    } else if (!mod && event.key.toLowerCase() === "v") {
      setTool("select");
    } else if (!mod && event.key.toLowerCase() === "h") {
      setTool("hand");
    } else if (!mod && event.key.toLowerCase() === "n") {
      event.preventDefault();
      props.onNewTask({});
    } else if (event.key === "Escape") {
      setSelected(new Set());
      props.onSelectTask(null);
    }
  };

  return (
    <ContextMenu onOpenChange={(open) => !open && setMenuTarget(null)}>
      <ContextMenuTrigger asChild>
        <div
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
            onNodeClick={onNodeClick}
            onNodeDoubleClick={onNodeDoubleClick}
            onPaneClick={() => props.onSelectTask(null)}
            onNodeContextMenu={(_event, node) => {
              const thread = byId.get(node.id);
              if (!thread) return setMenuTarget(null);
              const multi = selected.has(node.id) && selected.size > 1;
              setMenuTarget(
                multi
                  ? { kind: "selection", threads: [...selected].map((id) => byId.get(id)).filter((x): x is TaskThread => Boolean(x)) }
                  : { kind: "card", thread },
              );
            }}
            onSelectionContextMenu={(_event, nodes) => {
              const picked = nodes.map((node) => byId.get(node.id)).filter((x): x is TaskThread => Boolean(x));
              setMenuTarget(picked.length > 1 ? { kind: "selection", threads: picked } : picked[0] ? { kind: "card", thread: picked[0] } : null);
            }}
            onPaneContextMenu={(event) => {
              setMenuTarget({ kind: "pane", at: flow.screenToFlowPosition({ x: event.clientX, y: event.clientY }) });
            }}
            onMoveEnd={(_event, viewport) => model.setViewport(viewport)}
            defaultViewport={model.viewport ?? undefined}
            fitView={!model.viewport}
            fitViewOptions={{ padding: 0.15 }}
            minZoom={0.15}
            maxZoom={2}
            selectionOnDrag={tool === "select"}
            selectionMode={SelectionMode.Partial}
            panOnDrag={tool === "hand" ? true : [1]}
            panOnScroll
            zoomOnDoubleClick={false}
            nodesConnectable={false}
            deleteKeyCode={null}
            multiSelectionKeyCode={["Meta", "Control", "Shift"]}
            proOptions={{ hideAttribution: true }}
          >
            <Background variant={BackgroundVariant.Dots} gap={22} size={1} color="var(--app-border)" />
          </ReactFlow>
          <CanvasToolbar
            tool={tool}
            onToolChange={setTool}
            onNewTask={() => props.onNewTask({})}
            onTidy={tidy}
            onUndo={model.history.undo}
            onRedo={model.history.redo}
            canUndo={model.history.canUndo}
            canRedo={model.history.canRedo}
          />
        </div>
      </ContextMenuTrigger>
      <CanvasContextMenu
        target={menuTarget}
        threads={threads}
        onNewTask={newTaskBelow}
        onTidy={tidy}
        onFit={() => void flow.fitView({ padding: 0.15, duration: 250 })}
        onTakeMeThere={props.onTakeMeThere}
        onOpenDetail={(thread) => props.onSelectTask(thread.id)}
        onSetParent={props.onSetParent}
        onMarkDone={props.onMarkDone}
        onReopen={props.onReopen}
        onArchive={props.onArchive}
        onRefreshDigest={props.onRefreshDigest}
        onDelete={props.onDelete}
        onMakeParent={props.onMakeParent}
      />
    </ContextMenu>
  );
}
