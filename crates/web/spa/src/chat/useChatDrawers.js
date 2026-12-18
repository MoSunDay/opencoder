// chat/useChatDrawers.js — 聚合会话弹窗与侧栏抽屉开关状态，避免 chat.jsx 膨胀（纯函数 Hook，无 class）。
import { useState } from 'react';

export function useChatDrawers() {
  const [modelOpen, setModelOpen] = useState(false);
  const [annoOpen, setAnnoOpen] = useState(false);
  const [annoText, setAnnoText] = useState('');
  const [configDrawerTab, setConfigDrawerTab] = useState(null);
  const [subtasksOpen, setSubtasksOpen] = useState(false);
  const [bgOpen, setBgOpen] = useState(false);
  const [extDrawerTab, setExtDrawerTab] = useState(null);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [promoteTodoOpen, setPromoteTodoOpen] = useState(false);

  return {
    modelOpen,
    setModelOpen,
    annoOpen,
    setAnnoOpen,
    annoText,
    setAnnoText,
    configDrawerTab,
    setConfigDrawerTab,
    subtasksOpen,
    setSubtasksOpen,
    bgOpen,
    setBgOpen,
    extDrawerTab,
    setExtDrawerTab,
    reviewOpen,
    setReviewOpen,
    promoteTodoOpen,
    setPromoteTodoOpen,
  };
}
