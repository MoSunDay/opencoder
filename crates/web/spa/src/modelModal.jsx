// modelModal.jsx — model picker for the chat toolbar's 模型 button and the
// /model slash command. GET /api/models lists configured ids (default first),
// POST /api/sessions/:id/model {value} switches (crates/web/src/api_model.rs).
// TUI parity: a pick while the session is idle applies at once
// ({ok, model}); while a drain runs it is QUEUED for the next request
// ({ok, model, queued:true}) and announced as such through onNotice — the
// applied receipt (`model_override_applied`) arrives later on the stream
// (chat/modelNotice.js). Only a real refusal (400/409/500) is an error.
// `persist_default` is deliberately omitted: switching is per-session here,
// like the TUI's /model. The endpoint broadcasts `model_switched`, so the
// transcript reflects the change by itself.

import { Alert, Button, Modal, Radio, Typography } from 'antd';
import { useEffect, useState } from 'react';
import { apiGet, apiPost } from './api.js';
import { err, ok } from './notice.js';

const { Text } = Typography;

export function ModelModal({ open, sessionId, nodeId, onClose, onNotice, onPicked }) {
  const [models, setModels] = useState([]);
  const [sel, setSel] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    if (!open) {
      return;
    }
    let alive = true;
    setModels([]);
    setSel('');
    setError('');
    apiGet('/api/models' + (nodeId ? '?node_id=' + encodeURIComponent(nodeId) : '')).then((j) => {
      if (!alive) {
        return;
      }
      const list = (j && j.models) || [];
      setModels(list);
      setSel(j && j.default && list.includes(j.default) ? j.default : (list[0] || ''));
    }).catch((e) => { if (alive) setError('读取模型失败: ' + e.message); });
    return () => {
      alive = false;
    };
  }, [open, nodeId]);

  const submit = async () => {
    if (!sessionId || !sel) {
      return;
    }
    setBusy(true);
    try {
      const j = await apiPost('/api/sessions/' + encodeURIComponent(sessionId) + '/model', { value: sel });
      const queued = Boolean(j && j.queued);
      onPicked?.({ model: (j && j.model) || sel, queued });
      if (onNotice) {
        // Running → queued for the next request (TUI parity); idle → applied now.
        onNotice(ok(queued ? '模型将在下一次请求生效: ' + sel : '模型已切换: ' + sel));
      }
      onClose();
    } catch (e) {
      if (onNotice) {
        onNotice(err('切换模型失败: ' + ((e && e.message) || '')));
      }
    }
    setBusy(false);
  };

  return (
    <Modal
      title="切换模型"
      open={open}
      onCancel={onClose}
      footer={[
        <Button key="cancel" onClick={onClose}>取消</Button>,
        <Button key="ok" type="primary" disabled={!sel || busy} onClick={submit}>确定</Button>,
      ]}
    >
      {error && <Alert type="error" showIcon title={error} style={{ marginBottom: 12 }} />}
      {!error && models.length === 0 ? <Text type="secondary">暂无可用模型</Text> : (
        <Radio.Group orientation="vertical" value={sel} onChange={(e) => setSel(e.target.value)}>
          {models.map((m) => (
            <Radio key={m} value={m} style={{ padding: '2px 0' }} styles={{ label: { minWidth: 0, overflowWrap: 'anywhere' } }}>{m}</Radio>
          ))}
        </Radio.Group>
      )}
    </Modal>
  );
}
