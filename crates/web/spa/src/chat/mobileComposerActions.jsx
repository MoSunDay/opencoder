// chat/mobileComposerActions.jsx — 移动端触屏快捷动作条与命令/技能/Agent/文件 Bottom Sheet 选择器（纯函数，无 class）。
//
// 仅在窄屏（≤767px）且有编辑权限时渲染；桌面端返回 null（零改动）。
// 支持单手点击芯片（act/plan、/、$、@、#、模型、排队）或在输入框手打 / $ @ # 弹出底部选择器，
// 附带顶部模糊搜索、分组切换与 ≥44px 触屏行高，复用 commandMenu.js 匹配与 useSessionCommands 门禁。
import { useEffect, useMemo, useState } from 'react';
import { Button, Empty, Input, Segmented, Typography } from 'antd';
import {
  COMMAND_CATALOG,
  agentsToCommands,
  filesToCommands,
  filterCommands,
  lastCommandToken,
  skillsToCommands,
} from '../commandMenu.js';
import { MONO_VAR } from '../ui/mono.js';
import { useCanEdit } from '../ui/permissions.jsx';
import { ResponsiveSheet } from '../ui/responsiveSheet.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';

const { Text } = Typography;

const SIGIL_BY_GROUP = { cmd: '/', skill: '$', agent: '@', file: '#' };
const GROUP_BY_SIGIL = { '/': 'cmd', '$': 'skill', '@': 'agent', '#': 'file' };

export function MobileComposerActions({
  input = '',
  modeKind = 'operator',
  sessionAgent = 'act',
  sessionId = null,
  nodeReady = false,
  canQueue = false,
  skills = [],
  agents = [],
  workspaceFiles = [],
  menuEntries = [],
  onToggleActPlan,
  onOpenModel,
  onOpenPromoteTodo,
  onQueue,
  onPickCommand,
  onInsertDirect,
}) {
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const canEdit = useCanEdit();
  const [chipGroup, setChipGroup] = useState(null);
  const [group, setGroup] = useState('cmd');
  const [search, setSearch] = useState('');
  const [dismissedToken, setDismissedToken] = useState('');

  const token = lastCommandToken(input);
  const tokenKey = token ? `${token.sigil}${token.query}` : '';
  const typedOpen = Boolean(
    narrow && canEdit && !chipGroup && token && menuEntries.length > 0 && tokenKey !== dismissedToken,
  );
  const sheetOpen = Boolean(narrow && canEdit && (chipGroup || typedOpen));

  useEffect(() => {
    if (!tokenKey) setDismissedToken('');
  }, [tokenKey]);

  useEffect(() => {
    if (typedOpen && token) {
      setGroup(GROUP_BY_SIGIL[token.sigil] || 'cmd');
      setSearch(token.query || '');
    }
  }, [typedOpen, tokenKey]);

  const catalogs = useMemo(() => ({
    cmd: COMMAND_CATALOG,
    skill: skillsToCommands(skills),
    agent: agentsToCommands(agents),
    file: filesToCommands(workspaceFiles),
  }), [skills, agents, workspaceFiles]);

  const activeEntries = useMemo(() => {
    const sigil = SIGIL_BY_GROUP[group] || '/';
    const list = catalogs[group] || [];
    const q = search.trim();
    if (!q) return list;
    return filterCommands(list, `${sigil}${q}`);
  }, [catalogs, group, search]);

  if (!narrow || !canEdit) return null;

  const openChip = (nextGroup) => {
    setChipGroup(nextGroup);
    setGroup(nextGroup);
    setSearch('');
  };

  const closeSheet = () => {
    if (typedOpen && tokenKey) setDismissedToken(tokenKey);
    setChipGroup(null);
    setSearch('');
  };

  const handleSelect = (entry) => {
    const fromChip = Boolean(chipGroup);
    setChipGroup(null);
    setSearch('');
    if (tokenKey) setDismissedToken(tokenKey);

    if (fromChip && !token && (entry.kind === 'skill' || entry.kind === 'file' || entry.kind === 'agentcmd')) {
      onInsertDirect?.(entry);
      return;
    }
    onPickCommand?.(entry);
  };

  const groupOptions = [
    { label: '命令 /', value: 'cmd' },
    { label: `技能 $ (${catalogs.skill.length})`, value: 'skill' },
    { label: `Agent @ (${catalogs.agent.length})`, value: 'agent' },
    ...(catalogs.file.length > 0 ? [{ label: `文件 # (${catalogs.file.length})`, value: 'file' }] : []),
  ];

  return (
    <>
      <div className="oc-mobile-quick-bar" role="toolbar" aria-label="快捷操作">
        {modeKind !== 'agent' ? (
          <Button
            size="small"
            className={`oc-mobile-quick-chip${sessionAgent === 'plan' ? ' oc-mobile-quick-chip--active' : ''}`}
            aria-label="切换 act 或 plan"
            disabled={!nodeReady}
            onClick={onToggleActPlan}
          >
            {sessionAgent === 'plan' ? 'plan ⇄ act' : 'act ⇄ plan'}
          </Button>
        ) : null}
        <Button size="small" className="oc-mobile-quick-chip" aria-label="打开命令选择器" onClick={() => openChip('cmd')}>
          / 命令
        </Button>
        <Button size="small" className="oc-mobile-quick-chip" aria-label="打开技能选择器" onClick={() => openChip('skill')}>
          $ 技能
        </Button>
        <Button size="small" className="oc-mobile-quick-chip" aria-label="打开 Agent 选择器" onClick={() => openChip('agent')}>
          @ Agent
        </Button>
        {catalogs.file.length > 0 ? (
          <Button size="small" className="oc-mobile-quick-chip" aria-label="打开工作区文件选择器" onClick={() => openChip('file')}>
            # 文件
          </Button>
        ) : null}
        <Button size="small" className="oc-mobile-quick-chip" aria-label="选择模型" disabled={!sessionId} onClick={onOpenModel}>
          模型
        </Button>
        <Button size="small" className="oc-mobile-quick-chip" aria-label="排队发送" disabled={!nodeReady || !canQueue} onClick={onQueue}>
          排队
        </Button>
        {onOpenPromoteTodo ? (
          <Button size="small" className="oc-mobile-quick-chip" aria-label="沉淀为项目 TODO" onClick={onOpenPromoteTodo}>
            转 TODO
          </Button>
        ) : null}
      </div>

      <ResponsiveSheet
        open={sheetOpen}
        title="快捷命令与引用"
        onClose={closeSheet}
        footer={null}
        rootClassName="oc-chat-command-sheet"
      >
        <div className="oc-chat-command-sheet-controls">
          <Input
            aria-label="搜索命令、技能或 Agent"
            allowClear
            value={search}
            placeholder="模糊搜索命令、技能、Agent 或文件…"
            onChange={(e) => setSearch(e.target.value)}
          />
          <div className="oc-chat-command-sheet-tabs">
            <Segmented
              size="small"
              value={group}
              options={groupOptions}
              onChange={(val) => {
                setGroup(val);
                setSearch('');
              }}
            />
          </div>
        </div>
        <div className="oc-chat-command-menu oc-chat-command-sheet-list">
          {activeEntries.length === 0 ? (
            <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="无匹配项" />
          ) : (
            activeEntries.map((entry) => (
              <button
                key={entry.cmd}
                type="button"
                className="oc-chat-command-row oc-chat-command-sheet-row"
                data-cmd={entry.cmd}
                onClick={() => handleSelect(entry)}
              >
                <Text strong style={{ fontFamily: MONO_VAR }}>{entry.cmd}</Text>
                {entry.desc ? <Text type="secondary" style={{ fontSize: 12 }}>{entry.desc}</Text> : null}
              </button>
            ))
          )}
        </div>
      </ResponsiveSheet>
    </>
  );
}
