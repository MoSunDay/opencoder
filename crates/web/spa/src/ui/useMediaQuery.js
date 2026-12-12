// useMediaQuery.js — 订阅式媒体查询 hook（纯函数式，无 class）。
//
// 返回 `query` 当前是否命中，并在结果变化（窗口缩放、旋转、指针类型切换）
// 时触发重渲染。实现走 matchMedia + useSyncExternalStore：订阅在 effect 里
// 挂 `change` 监听、卸载时摘除；快照是布尔值，React 用 Object.is 去重。
// window.matchMedia 缺失（SSR、旧内核、未垫片的 jsdom）或查询串非法时一律
// 视为「未命中」——调用方按宽屏 / 悬停友好的缺省分支渲染，而不是抛错。

import { useCallback, useSyncExternalStore } from 'react';

/// 与 app.css 的窄屏断点（`@media (max-width: 767px)`）同一条查询串：CSS 负责
/// 布局，JS 侧的结构切换（抽屉 vs 内联侧栏）必须与之同源，否则 768px 两侧会
/// 出现 CSS 与 DOM 不一致的窗口。
export const NARROW_SCREEN_QUERY = '(max-width: 767px)';
export const COARSE_POINTER_QUERY = '(pointer: coarse)';

function matchMediaList(query) {
  try {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return null;
    return window.matchMedia(query);
  } catch {
    return null; // 非法查询串 / 实现抛错：按未命中处理
  }
}

export function useMediaQuery(query) {
  const subscribe = useCallback((onChange) => {
    const list = matchMediaList(query);
    if (!list) return () => {};
    list.addEventListener('change', onChange);
    return () => list.removeEventListener('change', onChange);
  }, [query]);
  return useSyncExternalStore(
    subscribe,
    () => matchMediaList(query)?.matches === true,
    () => false, // 服务端 / 首帧无 DOM：恒为未命中
  );
}
