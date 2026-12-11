import type { Graph } from "@antv/g6";
import { EdgeEvent, GraphEvent, NodeEvent } from "@antv/g6";
import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import type { GraphData } from "../../../types";
import { NODE_WIDTH, focusNodeId, graphFrameKey, nodeHeight, resolveAutoFrame } from "./presentation";

type Input = {
  container: RefObject<HTMLDivElement>;
  data: GraphData;
  centerIds: string[];
  focusKey?: string;
  loading: boolean;
  selectedNodeId?: string;
  selectedEdgeId?: string;
  onNodeClick: (id: string) => void;
  onEdgeClick: (id: string) => void;
  focusRequest?: { id: string; sequence: number };
};
type Click = { target: { id: string } };

export function useCanvasRuntime(input: Input) {
  const current = useRef(input);
  current.current = input;
  const graphRef = useRef<Graph>();
  const focused = useRef("");
  const framedAtVisibleSize = useRef(false);
  const handledFocus = useRef(0);
  const resizeFrame = useRef(0);
  const resizeObserver = useRef<ResizeObserver>();
  const [zoom, setZoom] = useState(1);
  const [runtimeError, setRuntimeError] = useState("");
  const perform = useCallback(async (action: (graph: Graph) => Promise<unknown>) => {
    const graph = graphRef.current;
    if (!graph || graph.destroyed) return;
    try { await action(graph); }
    catch (reason) { if (!graph.destroyed) setRuntimeError(reason instanceof Error ? reason.message : "画布操作失败"); }
  }, []);
  const updateZoom = useCallback(() => {
    const graph = graphRef.current;
    if (!graph || graph.destroyed) return;
    setZoom(graph.getZoom());
  }, []);
  const focus = useCallback(async (id: string) => {
    await perform(async (graph) => {
      if (!graph.getNodeData().some((node) => node.id === id)) return;
      const [x, y] = graph.getViewportByCanvas(graph.getElementPosition(id));
      const [cx, cy] = graph.getCanvasCenter();
      await graph.translateBy([cx - x, cy - y], false);
    });
  }, [perform]);
  const autoFrame = useCallback(async (ensureRender = false) => {
    await perform(async (graph) => {
      const container = current.current.container.current;
      if (container && container.clientWidth > 0 && container.clientHeight > 0 && typeof graph.getSize === "function") {
        const [width, height] = graph.getSize();
        if (width !== container.clientWidth || height !== container.clientHeight) {
          graph.setSize(container.clientWidth, container.clientHeight);
        }
      }
      if (ensureRender) {
        // FlowDirectionGraph keeps the G6 instance when data changes. Render
        // first so fit and centering read committed layout coordinates.
        if (typeof graph.render === "function") await graph.render();
        else await graph.draw();
        if (graph.destroyed) return;
      }
      await graph.fitView(undefined, false);
      if (graph.destroyed) return;
      const decision = resolveAutoFrame(graph.getZoom());
      if (decision.adjustZoom) {
        await graph.zoomTo(decision.zoom, false);
        if (graph.destroyed) return;
      }
      if (typeof graph.fitCenter === "function") {
        await graph.fitCenter(false);
        updateZoom();
        return;
      }
      const { data, centerIds } = current.current;
      const id = focusNodeId(data, centerIds);
      if (id && graph.getNodeData().some((node) => node.id === id)) {
        const [x, y] = graph.getViewportByCanvas(graph.getElementPosition(id));
        const [cx, cy] = graph.getCanvasCenter();
        await graph.translateBy([cx - x, cy - y], false);
      }
      updateZoom();
    });
  }, [perform, updateZoom]);
  const applyRequestedFocus = useCallback(() => {
    const request = current.current.focusRequest;
    if (!request || handledFocus.current === request.sequence || !graphRef.current?.getNodeData().some((node) => node.id === request.id)) return;
    handledFocus.current = request.sequence;
    void focus(request.id);
  }, [focus]);
  const applyFocus = useCallback((ensureRender = false) => {
    const { data, centerIds, focusKey, loading, container } = current.current;
    const key = graphFrameKey(focusKey, centerIds, data);
    if (loading || key === focused.current || !data.nodes.length) return;
    const id = focusNodeId(data, centerIds);
    const graph = graphRef.current;
    if (id && graph && !graph.destroyed && graph.getNodeData().some((node) => node.id === id)) {
      focused.current = key;
      const el = container.current;
      framedAtVisibleSize.current = Boolean(el && el.clientWidth > 0 && el.clientHeight > 0);
      void autoFrame(ensureRender).then(() => {
        const request = current.current.focusRequest;
        if (request && handledFocus.current !== request.sequence && graphRef.current?.getNodeData().some((node) => node.id === request.id)) {
          handledFocus.current = request.sequence;
          void focus(request.id);
        }
      });
    }
  }, [autoFrame, focus]);
  const select = useCallback(() => {
    const graph = graphRef.current;
    if (!graph || graph.destroyed) return;
    const { selectedNodeId, selectedEdgeId } = current.current;
    const states = Object.fromEntries([...graph.getNodeData(), ...graph.getEdgeData()]
      .map((item) => [item.id, item.id === selectedNodeId || item.id === selectedEdgeId ? ["selected"] : []]));
    void perform((live) => live.setElementState(states, false));
  }, [perform]);
  const onReady = useCallback((graph: Graph) => {
    if (graph.destroyed) return;
    if (graphRef.current !== graph) {
      graphRef.current = graph;
      focused.current = "";
      framedAtVisibleSize.current = false;
      graph.on(NodeEvent.CLICK, (event) => { if (!current.current.loading) current.current.onNodeClick(String((event as Click).target.id)); });
      graph.on(EdgeEvent.CLICK, (event) => { if (!current.current.loading) current.current.onEdgeClick(String((event as Click).target.id)); });
      graph.on(GraphEvent.AFTER_TRANSFORM, updateZoom);
      let anchor: ReturnType<Graph["getViewportCenter"]> | undefined;
      graph.on(GraphEvent.BEFORE_SIZE_CHANGE, () => { if (!graph.destroyed) anchor = graph.getCanvasByViewport(graph.getCanvasCenter()); });
      graph.on(GraphEvent.AFTER_SIZE_CHANGE, () => {
        if (!anchor || graph.destroyed) return;
        const [x, y] = graph.getViewportByCanvas(anchor);
        const [cx, cy] = graph.getCanvasCenter();
        void perform((live) => live.translateBy([cx - x, cy - y], false));
        cancelAnimationFrame(resizeFrame.current);
        // Responsive headers can resize the canvas more than once in one frame.
        // Wait for their layout to settle before checking the observation center.
        resizeFrame.current = requestAnimationFrame(() => {
          resizeFrame.current = requestAnimationFrame(() => {
            if (graph.destroyed || graphRef.current !== graph) return;
            const { data, centerIds, selectedNodeId, focusRequest, loading } = current.current;
            if (loading) return;
            const id = focusNodeId(data, [focusRequest?.id, selectedNodeId, ...centerIds].filter((value): value is string => Boolean(value)));
            if (!id || !graph.getNodeData().some((node) => node.id === id)) return;
            const [px, py] = graph.getViewportByCanvas(graph.getElementPosition(id));
            const [halfWidth, halfHeight] = graph.getCanvasCenter();
            const node = data.nodes.find((item) => item.id === id)!;
            const marginX = Math.min(halfWidth, NODE_WIDTH * graph.getZoom() / 2 + 12);
            const marginY = Math.min(halfHeight, nodeHeight(node.name || node.id) * graph.getZoom() / 2 + 12);
            if (px < marginX || py < marginY || px > halfWidth * 2 - marginX || py > halfHeight * 2 - marginY) void focus(id);
          });
        });
      });
      resizeObserver.current?.disconnect();
      const container = current.current.container.current;
      if (container) {
        resizeObserver.current = new ResizeObserver(() => {
          if (graph.destroyed || graphRef.current !== graph) return;
          const { clientWidth: width, clientHeight: height } = container;
          if (width > 0 && height > 0) {
            graph.setSize(width, height);
            if (!framedAtVisibleSize.current && current.current.data.nodes.length && !current.current.loading) {
              focused.current = "";
              applyFocus(false);
            }
          }
        });
        resizeObserver.current.observe(container);
      }
    }
    setRuntimeError("");
    updateZoom();
    select();
    applyFocus(false);
    applyRequestedFocus();
  }, [applyFocus, applyRequestedFocus, select, updateZoom, perform, focus]);
  useEffect(() => () => { cancelAnimationFrame(resizeFrame.current); resizeObserver.current?.disconnect(); }, []);
  useEffect(() => { select(); }, [input.selectedNodeId, input.selectedEdgeId, select]);
  const frameKey = graphFrameKey(input.focusKey, input.centerIds, input.data);
  useEffect(() => {
    if (input.loading || !input.data.nodes.length || frameKey === focused.current) return;
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => applyFocus(true));
    });
    return () => cancelAnimationFrame(frame);
  }, [frameKey, input.loading, input.data.nodes.length, applyFocus]);
  useEffect(applyRequestedFocus, [input.focusRequest, applyRequestedFocus]);
  const onZoom = (action: "in" | "out" | "reset" | "fit") => void perform(async (graph) => {
    if (action === "fit") {
      await graph.fitView(undefined, false);
      if (!graph.destroyed && typeof graph.fitCenter === "function") await graph.fitCenter(false);
    }
    else if (action === "reset") await graph.zoomTo(1, false);
    else await graph.zoomBy(action === "in" ? 1.2 : 1 / 1.2, false);
  });
  const onDestroy = useCallback(() => {
    cancelAnimationFrame(resizeFrame.current);
    resizeObserver.current?.disconnect();
    graphRef.current = undefined;
    framedAtVisibleSize.current = false;
  }, []);
  return { onReady, onDestroy, onFocus: (id: string) => void focus(id), autoFrame: () => void autoFrame(false), onZoom, zoom, runtimeError };
}
