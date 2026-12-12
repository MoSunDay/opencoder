// chat/extensionsDrawer.jsx — /skill 与 /mcp 会话级目录查看与快捷启停抽屉（纯函数组件，无 class）。
//
// 桌面（≥768px）：右侧 Drawer；
// 移动端（≤767px）：底部 Bottom Sheet Drawer，支持实时搜索过滤、点击一键插入 `$skill `、
// 有编辑权限时按作用域切换 Skill 默认注入与 MCP Server 启停并触发 ReloadConfig；
// 只读角色自动降级为纯浏览模式。
import { useCallback, useEffect, useRef, useState } from 'react';
import { Alert, Button, Drawer, Empty, Input, Select, Space, Spin, Switch, Tabs, Tag, Typography } from 'antd';
import { apiGet, apiPatch } from '../api.js';
import { err, ok } from '../notice.js';
import { MONO_VAR } from '../ui/mono.js';
import { useCanEdit } from '../ui/permissions.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import { CONFIG_SCOPES, configEndpoint } from './configEnvModel.js';
import {
  buildMcpTogglePatch,
  buildSkillTogglePatch,
  extractMcpServers,
  filterExtensions,
  normalizeSkills,
} from './extensionsModel.js';

const { Text } = Typography;

export function ExtensionsDrawer({
  open,
  initialTab = 'skill',
  nodeId,
  onClose,
  onNotice,
  onInsertSkill,
}) {
  const canEdit = useCanEdit();
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const [tab, setTab] = useState(initialTab);
  const [query, setQuery] = useState('');
  const [scope, setScope] = useState('repo');

  const [skills, setSkills] = useState([]);
  const [skillsLoading, setSkillsLoading] = useState(false);
  const [skillsError, setSkillsError] = useState('');

  const [mcps, setMcps] = useState([]);
  const [mcpLoading, setMcpLoading] = useState(false);
  const [mcpError, setMcpError] = useState('');

  const [togglingKey, setTogglingKey] = useState('');
  const skillsReqRef = useRef(0);
  const mcpReqRef = useRef(0);

  useEffect(() => {
    if (open) {
      setTab(initialTab === 'mcp' ? 'mcp' : 'skill');
      setQuery('');
    }
  }, [open, initialTab]);

  const loadSkills = useCallback(async () => {
    const reqId = ++skillsReqRef.current;
    setSkillsLoading(true);
    setSkillsError('');
    try {
      const path = '/api/skills' + (nodeId ? '?node_id=' + encodeURIComponent(nodeId) : '');
      const res = await apiGet(path);
      if (skillsReqRef.current !== reqId) return;
      setSkills(normalizeSkills(res && res.skills));
    } catch (e) {
      if (skillsReqRef.current !== reqId) return;
      setSkills([]);
      setSkillsError((e && e.message) || '读取 Skill 目录失败');
    } finally {
      if (skillsReqRef.current === reqId) setSkillsLoading(false);
    }
  }, [nodeId]);

  const loadMcps = useCallback(async () => {
    const reqId = ++mcpReqRef.current;
    setMcpLoading(true);
    setMcpError('');
    try {
      const res = await apiGet(configEndpoint('/api/config', nodeId));
      if (mcpReqRef.current !== reqId) return;
      setMcps(extractMcpServers(res));
    } catch (e) {
      if (mcpReqRef.current !== reqId) return;
      setMcps([]);
      setMcpError((e && e.message) || '读取 MCP 配置失败');
    } finally {
      if (mcpReqRef.current === reqId) setMcpLoading(false);
    }
  }, [nodeId]);

  const reloadAll = useCallback(() => {
    loadSkills();
    loadMcps();
  }, [loadSkills, loadMcps]);

  useEffect(() => {
    if (!open) return undefined;
    reloadAll();
    return () => {
      skillsReqRef.current += 1;
      mcpReqRef.current += 1;
    };
  }, [open, nodeId, reloadAll]);

  const toggleSkill = async (item, nextEnabled) => {
    if (!canEdit || togglingKey) return;
    const key = `skill:${item.name}`;
    setTogglingKey(key);
    try {
      await apiPatch(configEndpoint('/api/config', nodeId, scope), buildSkillTogglePatch(item.name, nextEnabled));
      onNotice?.(ok(`Skill「${item.name}」已${nextEnabled ? '开启默认注入' : '关闭默认注入'}`));
      await loadSkills();
    } catch (e) {
      onNotice?.(err('更新 Skill 状态失败: ' + ((e && e.message) || '未知错误')));
    } finally {
      setTogglingKey('');
    }
  };

  const toggleMcp = async (item, nextEnabled) => {
    if (!canEdit || togglingKey) return;
    const key = `mcp:${item.name}`;
    setTogglingKey(key);
    try {
      await apiPatch(configEndpoint('/api/config', nodeId, scope), buildMcpTogglePatch(item.name, nextEnabled));
      onNotice?.(ok(`MCP「${item.name}」已${nextEnabled ? '启用' : '停用'}并触发重载`));
      await loadMcps();
    } catch (e) {
      onNotice?.(err('更新 MCP 状态失败: ' + ((e && e.message) || '未知错误')));
    } finally {
      setTogglingKey('');
    }
  };

  const filteredSkills = filterExtensions(skills, query);
  const filteredMcps = filterExtensions(mcps, query);

  const skillTab = (
    <Spin spinning={skillsLoading}>
      <Space orientation="vertical" size={8} style={{ width: '100%' }}>
        {skillsError ? (
          <Alert
            type="error"
            showIcon
            title={skillsError}
            action={<Button size="small" onClick={() => loadSkills()}>重试</Button>}
          />
        ) : filteredSkills.length === 0 ? (
          <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={skills.length ? '无匹配的 Skill' : '当前节点暂无可用 Skill'} />
        ) : (
          filteredSkills.map((item) => (
            <div
              key={item.name}
              style={{
                border: '1px solid var(--oc-border)',
                borderRadius: 8,
                padding: '8px 10px',
                display: 'flex',
                flexDirection: 'column',
                gap: 6,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                <Space size={6} wrap>
                  <Text strong style={{ fontFamily: MONO_VAR }}>${item.name}</Text>
                  <Tag color={item.enabled ? 'green' : 'default'} style={{ marginInlineEnd: 0 }}>
                    {item.enabled ? '默认注入' : '按需引用'}
                  </Tag>
                </Space>
                <Space size={8}>
                  {onInsertSkill ? (
                    <Button size="small" type="primary" onClick={() => onInsertSkill(item.name)}>
                      插入
                    </Button>
                  ) : null}
                  <Switch
                    size="small"
                    aria-label={`切换 Skill ${item.name}`}
                    checked={item.enabled}
                    loading={togglingKey === `skill:${item.name}`}
                    disabled={!canEdit || Boolean(togglingKey)}
                    onChange={(checked) => toggleSkill(item, checked)}
                  />
                </Space>
              </div>
              {item.description ? <Text type="secondary" style={{ fontSize: 12 }}>{item.description}</Text> : null}
            </div>
          ))
        )}
      </Space>
    </Spin>
  );

  const mcpTab = (
    <Spin spinning={mcpLoading}>
      <Space orientation="vertical" size={8} style={{ width: '100%' }}>
        {mcpError ? (
          <Alert
            type="error"
            showIcon
            title={mcpError}
            action={<Button size="small" onClick={() => loadMcps()}>重试</Button>}
          />
        ) : filteredMcps.length === 0 ? (
          <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={mcps.length ? '无匹配的 MCP Server' : '当前节点未配置 MCP Server'} />
        ) : (
          filteredMcps.map((item) => (
            <div
              key={item.name}
              style={{
                border: '1px solid var(--oc-border)',
                borderRadius: 8,
                padding: '8px 10px',
                display: 'flex',
                flexDirection: 'column',
                gap: 6,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                <Space size={6} wrap>
                  <Text strong style={{ fontFamily: MONO_VAR }}>{item.name}</Text>
                  <Tag color={item.transport === 'sse' ? 'purple' : 'blue'} style={{ marginInlineEnd: 0 }}>
                    {item.transport}
                  </Tag>
                  <Tag color={item.enabled ? 'green' : 'default'} style={{ marginInlineEnd: 0 }}>
                    {item.enabled ? '已启用' : '已停用'}
                  </Tag>
                </Space>
                <Switch
                  size="small"
                  aria-label={`切换 MCP ${item.name}`}
                  checked={item.enabled}
                  loading={togglingKey === `mcp:${item.name}`}
                  disabled={!canEdit || Boolean(togglingKey)}
                  onChange={(checked) => toggleMcp(item, checked)}
                />
              </div>
              <Text type="secondary" style={{ fontFamily: MONO_VAR, fontSize: 12, wordBreak: 'break-all' }}>
                {item.summary}
              </Text>
            </div>
          ))
        )}
      </Space>
    </Spin>
  );

  return (
    <Drawer
      rootClassName={narrow ? 'oc-chat-bottom-sheet' : undefined}
      title="Skill 与 MCP 目录"
      placement={narrow ? 'bottom' : 'right'}
      size={narrow ? '78dvh' : 'min(92vw, 480px)'}
      open={open}
      onClose={onClose}
      destroyOnHidden
      extra={<Button size="small" onClick={reloadAll} loading={skillsLoading || mcpLoading}>刷新</Button>}
    >
      <Space orientation="vertical" size={10} style={{ width: '100%' }}>
        {!canEdit ? (
          <Alert type="info" showIcon title="只读模式：当前账号仅可浏览 Skill 与 MCP 目录，启停开关已禁用。" />
        ) : null}
        <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
          <Input
            aria-label="搜索 Skill 或 MCP"
            size="small"
            allowClear
            value={query}
            placeholder="搜索名称、描述或命令…"
            onChange={(e) => setQuery(e.target.value)}
            style={{ flex: '1 1 180px' }}
          />
          <Select
            aria-label="扩展配置作用域"
            size="small"
            value={scope}
            options={CONFIG_SCOPES}
            disabled={!canEdit || Boolean(togglingKey)}
            onChange={setScope}
            style={{ minWidth: 130 }}
          />
        </div>
        <Tabs
          activeKey={tab}
          onChange={setTab}
          items={[
            { key: 'skill', label: `/skill (${skills.length})`, children: skillTab },
            { key: 'mcp', label: `/mcp (${mcps.length})`, children: mcpTab },
          ]}
        />
      </Space>
    </Drawer>
  );
}
