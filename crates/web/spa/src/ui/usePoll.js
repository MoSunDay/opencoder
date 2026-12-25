// usePoll.js — 可见性感知的轮询 hook（纯函数式，无 class）。
//
// 全仓轮询的共同契约：挂载即首拉（first，通常负责响亮的 loading 遮罩），
// 之后按 intervalMs 静默轮询（poll，不闪遮罩）。document.hidden 时挂起
// 定时器（后台标签页不再空转），visibilitychange 回前台立即补拉一次并
// 重启完整间隔。回调里自己决定错误处理：轮询失败请保留旧数据，只更新
// 错误文案——清空列表会让共享的消费方跟着闪没。
//
// 回调身份变化不重置定时器（ref 持有最新值）；deps 变化（如筛选值）
// 重新执行 first 并重置节奏。

import { useEffect, useRef } from 'react';

/// 纯函数式可见性感知定时器（带异步 inFlight 防重入、隐藏标签页自动挂起、
/// 切回前台立即补拉并重启间隔），供命令式 useEffect（如含 AbortController/SSE）复用。
export function startVisibilityPoll(fn, intervalMs) {
  let disposed = false;
  let timer = null;
  let inFlight = false;
  const isHidden = () => typeof document !== 'undefined' && Boolean(document.hidden);
  const stopTimer = () => { if (timer !== null) { clearInterval(timer); timer = null; } };
  const runPoll = () => {
    if (disposed || inFlight) return;
    const result = fn?.();
    if (result && typeof result.then === 'function') {
      inFlight = true;
      Promise.resolve(result).catch(() => {}).finally(() => { inFlight = false; });
    }
  };
  const startTimer = () => { stopTimer(); timer = setInterval(runPoll, intervalMs); };
  const onVisibility = () => {
    if (isHidden()) { stopTimer(); return; }
    runPoll();
    startTimer();
  };
  if (!isHidden()) startTimer();
  if (typeof document !== 'undefined') document.addEventListener('visibilitychange', onVisibility);
  return () => {
    disposed = true;
    stopTimer();
    if (typeof document !== 'undefined') document.removeEventListener('visibilitychange', onVisibility);
  };
}

export function usePoll({ first, poll, intervalMs, enabled = true, deps = [] }) {
  const firstRef = useRef(first);
  const pollRef = useRef(poll);
  useEffect(() => {
    firstRef.current = first;
    pollRef.current = poll;
  });
  useEffect(() => {
    if (!enabled) return undefined;
    firstRef.current?.();
    return startVisibilityPoll(() => pollRef.current?.(), intervalMs);
    // deps 是调用方声明的重挂载键（如筛选值），与 enabled / intervalMs 一起重置节奏。
  }, [enabled, intervalMs, ...deps]);
}
