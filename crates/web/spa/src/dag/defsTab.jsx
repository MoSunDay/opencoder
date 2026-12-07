import { EditButton } from '../ui/permissions.jsx';
// defsTab.jsx — DAG「定义」tab: definitions table (name /
// updated_at / actions) + dispatch modal (optional target node from the
// current fleet) + create/edit drawer (defEditor.jsx).
// Endpoints: GET /api/dag/defs, POST /api/dag/defs, DELETE /api/dag/defs/:id,
// POST /api/dag/defs/:id/dispatch {node_id?} → {run_id}.
// The save envelope carries the definition's current memory estimate
// (envelope metadata next to `spec`); see definitionEnvelope.js.

import { Alert, Button, Drawer, Input, Popconfirm, Select, Space, Table, Tag, Typography } from 'antd';
import { useCallback, useEffect, useRef, useState } from 'react';
import { apiDel, apiGet, apiPost } from '../api.js';
import { TimeText } from '../ui/timeText.jsx';
import { useMessage } from '../ui/appMessage.js';
import { useNodes } from '../fleet/useNodes.js';
import { newId, nodeOptions as buildNodeOptions } from '../fleet/model.js';
import { DefEditor } from './defEditor.jsx';
import { estimateOf, fmtBytes, saveEnvelope } from './definitionEnvelope.js';
import { err } from '../notice.js';
import { DynamicBatches } from './dynamic/batches.jsx';
import { dispatchInput, inputNodes } from './dynamic/model.js';

const { Text } = Typography;

export function DefsTab({ onNotice, onDispatched, initialPrompt = '' }) {
  const msg = useMessage();
  const { nodes, error: nodesError } = useNodes();
  const [rows, setRows] = useState([]);
  const [loading, setLoading] = useState(false);
  const [editorOpen, setEditorOpen] = useState(false);
  const [editing, setEditing] = useState(null); // def being edited, null = create
  const [saving, setSaving] = useState(false);
  const [dispatchFor, setDispatchFor] = useState(null); // def row in dispatch modal
  const [dispatchNode, setDispatchNode] = useState(undefined);
  const [dispatching, setDispatching] = useState(false);
  const [search, setSearch] = useState('');
  const [batches, setBatches] = useState({});
  const [prompt, setPrompt] = useState(initialPrompt);
  const alive = useRef(true);
  const attempt = useRef(null);

  const load = useCallback(
    async (silent) => {
      if (!silent) {
        setLoading(true);
      }
      try {
        const list = await apiGet('/api/dag/defs');
        if (!alive.current) {
          return;
        }
        setRows(Array.isArray(list) ? list : []);
      } catch (e) {
        if (!silent && alive.current && onNotice) {
          onNotice(err('获取工作流定义失败: ' + (e && e.message)));
        }
      } finally {
        if (alive.current && !silent) {
          setLoading(false);
        }
      }
    },
    [onNotice],
  );

  useEffect(() => {
    alive.current = true;
    load(false);
    return () => {
      alive.current = false;
    };
  }, [load]);

  const save = async (spec, estimateBytes) => {
    setSaving(true);
    try {
      await apiPost('/api/dag/defs', saveEnvelope(spec, estimateBytes));
    } finally {
      if (alive.current) {
        setSaving(false);
      }
    }
    await load(true);
    setEditorOpen(false);
  };

  const remove = async (id) => {
    try {
      await apiDel('/api/dag/defs/' + encodeURIComponent(id));
      await load(true);
    } catch (e) {
      if (onNotice) {
        onNotice(err('删除定义失败: ' + (e && e.message)));
      }
    }
  };

  const dispatch = async () => {
    const def = dispatchFor;
    if (!def) {
      return;
    }
    let input;
    try {
      input = dispatchInput(def.spec, batches);
      if (prompt.trim()) {
        if (Array.isArray(input)) throw new Error('该 DAG 使用根数组输入，不能同时带入任务说明');
        input.prompt = prompt.trim();
      }
    } catch (e) { msg.error(e.message); return; }
    const key = JSON.stringify([def.id, dispatchNode, input]);
    if (attempt.current?.key !== key) attempt.current = { key, id: newId('dag') };
    setDispatching(true);
    try {
      const j = await apiPost(
        '/api/dag/defs/' + encodeURIComponent(def.id) + '/dispatch',
        { id: attempt.current.id, ...(inputNodes(def.spec).length || prompt.trim() ? { input } : {}), ...(dispatchNode ? { node_id: dispatchNode } : {}) },
      );
      const runId = j && j.run_id ? j.run_id : '';
      if (onNotice) {
        onNotice(err(''));
      }
      msg.success('已派发，运行 ID: ' + (runId ? runId.slice(0, 8) : '(unknown)'));
      attempt.current = null;
      setDispatchFor(null);
      if (onDispatched) {
        onDispatched(runId);
      }
    } catch (e) {
      if (onNotice) {
        onNotice(err('派发失败: ' + (e && e.message)));
      }
    } finally {
      if (alive.current) {
        setDispatching(false);
      }
    }
  };

  const columns = [
    {
      title: '名称',
      dataIndex: 'name',
      key: 'name',
      render: (v, r) => (
        <Space orientation="vertical" size={0}>
          <Text strong>{v || r.id}</Text>
          {r.error ? <Tag color="warning" style={{ marginTop: 2 }}>定义无法解析：{r.error}</Tag> : null}
          {r.spec && r.spec.description ? <Text type="secondary" style={{ fontSize: 12 }}>{r.spec.description}</Text> : null}
          {estimateOf(r) !== null ? <Text type="secondary" style={{ fontSize: 12 }}>内存预估 ≈ {fmtBytes(r.memory_estimate_bytes)}</Text> : null}
        </Space>
      ),
    },
    {
      title: '更新时间',
      dataIndex: 'updated_at',
      key: 'updated_at',
      width: 130,
      render: (ts) => <TimeText ts={ts} />,
    },
    {
      title: '操作',
      key: 'ops',
      width: 230,
      render: (_, r) => (
        <Space>
          <EditButton
            size="small"
            type="link"
            disabled={!!r.error}
            onClick={() => { setDispatchNode(undefined); setBatches({}); setDispatchFor(r); }}
          >
            派发
          </EditButton>
          <EditButton
            size="small"
            type="link"
            disabled={!!r.error}
            onClick={() => {
              setEditing(r);
              setEditorOpen(true);
            }}
          >
            编辑
          </EditButton>
          <Popconfirm
            title="删除该定义？"
            description="不影响已派发的运行（运行持有 spec 快照）。"
            okText="删除"
            okButtonProps={{ danger: true }}
            cancelText="取消"
            onConfirm={() => remove(r.id)}
          >
            <EditButton size="small" type="link" danger>删除</EditButton>
          </Popconfirm>
        </Space>
      ),
    },
  ];

  // 搜索框为受控组件：按定义名称/ID（忽略大小写）过滤本地列表，不入服务端。
  const query = search.trim().toLowerCase();
  const visible = query
    ? rows.filter((r) => [r.name, r.id].some((v) => String(v || '').toLowerCase().includes(query)))
    : rows;

  const dispatchNodeOptions = buildNodeOptions(nodes || [], 'dag');

  return (
    <Space orientation="vertical" size={12} style={{ width: '100%' }}>
      <Space wrap style={{ maxWidth: '100%' }}>
        <Input.Search
          allowClear
          style={{ minWidth: 220 }}
          placeholder="搜索定义名称 / ID"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          aria-label="dag-def-search"
        />
        <EditButton
          type="primary"
          onClick={() => {
            setEditing(null);
            setEditorOpen(true);
          }}
        >
          新建定义
        </EditButton>
        <Button onClick={() => load(false)}>刷新</Button>
      </Space>
      <Table
        rowKey="id"
        size="middle"
        columns={columns}
        dataSource={visible}
        loading={loading}
        pagination={false}
        locale={{ emptyText: '暂无工作流定义' }}
      />
      <DefEditor
        open={editorOpen}
        def={editing}
        saving={saving}
        onClose={() => setEditorOpen(false)}
        onSave={save}
      />
      <Drawer
        title={'派发「' + ((dispatchFor && dispatchFor.name) || '') + '」'}
        open={!!dispatchFor}
        onClose={() => setDispatchFor(null)}
        size={600}
        destroyOnHidden
        extra={<Space><Button onClick={() => setDispatchFor(null)}>取消</Button><EditButton type="primary" loading={dispatching} onClick={dispatch}>确认派发</EditButton></Space>}
      >
        <Space orientation="vertical" size={8} style={{ width: '100%' }}>
          <Text type="secondary">整个工作流会在同一个节点完成。留空时由服务端选择当前可用节点。</Text>
          {nodesError && <Alert type="error" showIcon title={nodesError} />}
          <Select
            style={{ width: '100%' }}
            allowClear
            placeholder="任意节点（默认）"
            value={dispatchNode}
            onChange={setDispatchNode}
            options={dispatchNodeOptions}
            notFoundContent="暂无可用 DAG 节点"
          />
          <DynamicBatches spec={dispatchFor?.spec} batches={batches} onChange={setBatches} />
          {initialPrompt && <Input.TextArea aria-label="DAG 任务要求" rows={5} value={prompt} onChange={(event) => setPrompt(event.target.value)} />}
        </Space>
      </Drawer>
    </Space>
  );
}
