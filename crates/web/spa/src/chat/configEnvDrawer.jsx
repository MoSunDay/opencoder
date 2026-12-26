// chat/configEnvDrawer.jsx — 会话侧 /config 生成参数与 /env 命名环境切换面板（纯函数组件，无 class）。
import { useCallback, useEffect, useState } from 'react';
import { Alert, Button, Drawer, Input, Segmented, Select, Space, Spin, Tabs, Tag, Typography } from 'antd';
import { apiGet, apiPatch } from '../api.js';
import { err, ok, warn } from '../notice.js';
import { EditButton, useCanEdit } from '../ui/permissions.jsx';
import { NARROW_SCREEN_QUERY, useMediaQuery } from '../ui/useMediaQuery.js';
import {
  CONFIG_SCOPES,
  REASONING_OPTIONS,
  TRI_BOOL_OPTIONS,
  buildEnvSwitchPatch,
  buildModeConfigPatch,
  configEndpoint,
  extractModeForm,
} from './configEnvModel.js';
import { ENV_BUSY_FLASH, envSwitchGate } from './sessionGates.js';

const { Text } = Typography;

const ENV_SOURCE_LABEL = {
  repo: '仓库 project.env',
  global: '全局默认 Env',
  none: '未启用',
};

export function ConfigEnvDrawer({
  open,
  initialTab = 'config',
  nodeId,
  busy = false,
  onClose,
  onNotice,
}) {
  const canEdit = useCanEdit();
  const narrow = useMediaQuery(NARROW_SCREEN_QUERY);
  const [tab, setTab] = useState(initialTab);
  const [mode, setMode] = useState('act');
  const [scope, setScope] = useState('repo');
  const [configData, setConfigData] = useState(null);
  const [configError, setConfigError] = useState('');
  const [configLoading, setConfigLoading] = useState(false);
  const [savingConfig, setSavingConfig] = useState(false);
  const [form, setForm] = useState(() => extractModeForm(null, 'act'));

  const [envState, setEnvState] = useState(null);
  const [envError, setEnvError] = useState('');
  const [envLoading, setEnvLoading] = useState(false);
  const [savingEnv, setSavingEnv] = useState(false);

  useEffect(() => {
    if (open) setTab(initialTab === 'env' ? 'env' : 'config');
  }, [open, initialTab]);

  const loadConfig = useCallback(async () => {
    setConfigLoading(true);
    setConfigError('');
    try {
      const data = await apiGet(configEndpoint('/api/config', nodeId));
      setConfigData(data || {});
      setForm(extractModeForm(data || {}, mode));
    } catch (e) {
      setConfigData(null);
      setConfigError((e && e.message) || '读取配置失败');
    } finally {
      setConfigLoading(false);
    }
  }, [nodeId, mode]);

  const loadEnvs = useCallback(async () => {
    setEnvLoading(true);
    setEnvError('');
    try {
      const data = await apiGet(configEndpoint('/api/config/envs', nodeId));
      setEnvState(data || { envs: [], active: null, source: 'none' });
    } catch (e) {
      setEnvState(null);
      setEnvError((e && e.message) || '读取 Env 列表失败');
    } finally {
      setEnvLoading(false);
    }
  }, [nodeId]);

  useEffect(() => {
    if (!open) return;
    loadConfig();
    loadEnvs();
  }, [open, nodeId]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (configData) setForm(extractModeForm(configData, mode));
  }, [configData, mode]);

  const saveConfig = async () => {
    if (!canEdit) return;
    const built = buildModeConfigPatch(mode, form);
    if (built.error) {
      onNotice?.(warn(built.error));
      return;
    }
    setSavingConfig(true);
    try {
      await apiPatch(configEndpoint('/api/config', nodeId, scope), built.patch);
      onNotice?.(ok(`已保存 ${mode} 生成参数（scope=${scope}）`));
      await loadConfig();
    } catch (e) {
      onNotice?.(err('保存配置失败: ' + ((e && e.message) || '未知错误')));
    } finally {
      setSavingConfig(false);
    }
  };

  const applyEnvAction = async (action, envName = '') => {
    if (!canEdit) return;
    if (envSwitchGate(busy) === 'skip') {
      onNotice?.(warn(ENV_BUSY_FLASH));
      return;
    }
    const built = buildEnvSwitchPatch(action, envName);
    if (built.error) {
      onNotice?.(warn(built.error));
      return;
    }
    setSavingEnv(true);
    try {
      await apiPatch(configEndpoint('/api/config', nodeId, built.scope), built.patch);
      const label = action === 'select' ? `已切换命名环境 → ${envName}`
        : action === 'disable' ? '已为当前仓库停用命名环境'
        : '已清除仓库 Env 覆盖，恢复默认继承';
      onNotice?.(ok(label));
      await Promise.all([loadEnvs(), loadConfig()]);
    } catch (e) {
      onNotice?.(err('切换命名环境失败: ' + ((e && e.message) || '未知错误')));
    } finally {
      setSavingEnv(false);
    }
  };

  const envBlocked = !canEdit || busy || savingEnv;

  const configTabContent = (
    <Spin spinning={configLoading}>
      <Space orientation="vertical" size={12} style={{ width: '100%' }}>
        {!canEdit ? (
          <Alert type="info" showIcon title="只读模式：当前账号仅可查看配置，无法修改保存。" />
        ) : null}
        {configError ? (
          <Alert
            type="error"
            showIcon
            title={configError}
            action={<Button size="small" onClick={loadConfig}>重试</Button>}
          />
        ) : (
          <>
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
              <Segmented
                aria-label="配置模式切换"
                size="small"
                value={mode}
                options={[{ value: 'act', label: 'Act 模式' }, { value: 'plan', label: 'Plan 模式' }]}
                onChange={setMode}
              />
              <Select
                aria-label="保存作用域"
                size="small"
                value={scope}
                options={CONFIG_SCOPES}
                disabled={!canEdit || savingConfig}
                onChange={setScope}
                style={{ minWidth: 140 }}
              />
            </div>

            <div>
              <Text type="secondary" style={{ fontSize: 12, display: 'block', marginBottom: 4 }}>思考深度 (reasoning_effort)</Text>
              <Select
                aria-label="思考深度"
                size="small"
                style={{ width: '100%' }}
                value={form.reasoning_effort}
                options={REASONING_OPTIONS}
                disabled={!canEdit || savingConfig}
                onChange={(v) => setForm((f) => ({ ...f, reasoning_effort: v }))}
              />
            </div>

            <div>
              <Text type="secondary" style={{ fontSize: 12, display: 'block', marginBottom: 4 }}>交错思考 (interleaved_thinking)</Text>
              <Select
                aria-label="交错思考"
                size="small"
                style={{ width: '100%' }}
                value={form.interleaved_thinking}
                options={TRI_BOOL_OPTIONS}
                disabled={!canEdit || savingConfig}
                onChange={(v) => setForm((f) => ({ ...f, interleaved_thinking: v }))}
              />
            </div>

            <div>
              <Text type="secondary" style={{ fontSize: 12, display: 'block', marginBottom: 4 }}>最大输出 Token (max_tokens，留空继承)</Text>
              <Input
                aria-label="最大输出 Token"
                size="small"
                value={form.max_tokens}
                placeholder={form.sharedHint?.max_tokens ? `继承共享值: ${form.sharedHint.max_tokens}` : '留空继承默认值'}
                disabled={!canEdit || savingConfig}
                onChange={(e) => setForm((f) => ({ ...f, max_tokens: e.target.value }))}
              />
            </div>

            <div>
              <Text type="secondary" style={{ fontSize: 12, display: 'block', marginBottom: 4 }}>上下文窗口上限 (context_limit，留空继承)</Text>
              <Input
                aria-label="上下文窗口上限"
                size="small"
                value={form.context_limit}
                placeholder={form.sharedHint?.context_limit ? `继承共享值: ${form.sharedHint.context_limit}` : '留空继承默认值'}
                disabled={!canEdit || savingConfig}
                onChange={(e) => setForm((f) => ({ ...f, context_limit: e.target.value }))}
              />
            </div>

            <div>
              <Text type="secondary" style={{ fontSize: 12, display: 'block', marginBottom: 4 }}>Prompt 缓存盐 (cache_salt)</Text>
              <Select
                aria-label="Prompt 缓存盐"
                size="small"
                style={{ width: '100%' }}
                value={form.cache_salt}
                options={TRI_BOOL_OPTIONS}
                disabled={!canEdit || savingConfig}
                onChange={(v) => setForm((f) => ({ ...f, cache_salt: v }))}
              />
            </div>

            <div>
              <Text type="secondary" style={{ fontSize: 12, display: 'block', marginBottom: 4 }}>多模态读图 (multimodal · view_image)</Text>
              <Select
                aria-label="多模态读图"
                size="small"
                style={{ width: '100%' }}
                value={form.multimodal}
                options={TRI_BOOL_OPTIONS}
                disabled={!canEdit || savingConfig}
                onChange={(v) => setForm((f) => ({ ...f, multimodal: v }))}
              />
            </div>

            <div>
              <Text type="secondary" style={{ fontSize: 12, display: 'block', marginBottom: 4 }}>Ultra Subagent 委派 (ultra)</Text>
              <Select
                aria-label="Ultra Subagent 委派"
                size="small"
                style={{ width: '100%' }}
                value={form.ultra}
                options={TRI_BOOL_OPTIONS}
                disabled={!canEdit || savingConfig}
                onChange={(v) => setForm((f) => ({ ...f, ultra: v }))}
              />
            </div>

            {!narrow ? (
              <Space>
                <EditButton type="primary" loading={savingConfig} disabled={!configData} onClick={saveConfig}>
                  保存配置
                </EditButton>
                <Button onClick={loadConfig} disabled={configLoading}>刷新</Button>
              </Space>
            ) : null}
          </>
        )}
      </Space>
    </Spin>
  );

  const envList = (envState && Array.isArray(envState.envs)) ? envState.envs : [];
  const envTabContent = (
    <Spin spinning={envLoading}>
      <Space orientation="vertical" size={12} style={{ width: '100%' }}>
        {busy ? <Alert type="warning" showIcon title={ENV_BUSY_FLASH} /> : null}
        {!canEdit ? (
          <Alert type="info" showIcon title="只读模式：当前账号仅可查看命名环境，无法切换。" />
        ) : null}
        {envError ? (
          <Alert
            type="error"
            showIcon
            title={envError}
            action={<Button size="small" onClick={loadEnvs}>重试</Button>}
          />
        ) : (
          <>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
              <Text strong>当前生效 Env：</Text>
              <Tag color={envState?.active ? 'green' : 'default'}>{envState?.active || '未启用'}</Tag>
              <Text type="secondary" style={{ fontSize: 12 }}>
                来源：{ENV_SOURCE_LABEL[envState?.source] || '未启用'}
              </Text>
            </div>

            <Space wrap>
              <EditButton size="small" disabled={envBlocked} onClick={() => applyEnvAction('disable')}>
                停用当前仓库 Env
              </EditButton>
              <EditButton size="small" disabled={envBlocked} onClick={() => applyEnvAction('clear')}>
                恢复默认继承
              </EditButton>
              <Button size="small" onClick={loadEnvs} disabled={envLoading}>刷新</Button>
            </Space>

            {envList.length === 0 ? (
              <Text type="secondary">节点暂无已创建的命名环境（~/.opencoder/envs）。</Text>
            ) : (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                {envList.map((item) => (
                  <div
                    key={item.name}
                    style={{
                      display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8,
                      padding: '8px 10px', border: '1px solid var(--oc-border)', borderRadius: 8,
                    }}
                  >
                    <Space size={6}>
                      <Text strong>{item.name}</Text>
                      {item.active ? <Tag color="green" style={{ marginInlineEnd: 0 }}>当前生效</Tag> : null}
                    </Space>
                    <EditButton
                      size="small"
                      type={item.active ? 'default' : 'primary'}
                      aria-label={item.active ? `已启用 ${item.name}` : `启用 ${item.name}`}
                      disabled={envBlocked || item.active}
                      onClick={() => applyEnvAction('select', item.name)}
                    >
                      {item.active ? '已启用' : '启用'}
                    </EditButton>
                  </div>
                ))}
              </div>
            )}
          </>
        )}
      </Space>
    </Spin>
  );

  return (
    <Drawer
      rootClassName={narrow ? 'oc-chat-bottom-sheet' : undefined}
      title="会话配置与命名环境"
      placement={narrow ? 'bottom' : 'right'}
      size={narrow ? '82dvh' : 'min(92vw, 440px)'}
      open={open}
      onClose={onClose}
      destroyOnHidden
      footer={narrow && tab === 'config' ? (
        <div className="oc-config-mobile-footer">
          <Button onClick={loadConfig} disabled={configLoading}>刷新</Button>
          <EditButton type="primary" loading={savingConfig} disabled={!configData} onClick={saveConfig}>
            保存配置
          </EditButton>
        </div>
      ) : null}
    >
      <Tabs
        activeKey={tab}
        onChange={setTab}
        items={[
          { key: 'config', label: '/config 生成参数', children: configTabContent },
          { key: 'env', label: '/env 命名环境', children: envTabContent },
        ]}
      />
    </Drawer>
  );
}
