import { EditButton } from '../ui/permissions.jsx';
// defEditor.jsx — create/edit drawer for a DAG definition with TWO edit
// modes: 画布 (visual canvas — editor/canvasEditor.jsx over a spec draft
// OBJECT, default) and JSON (textarea power mode over the same draft).
// Local validation feedback (specValidate.js) plus the server's 400 problem
// list when POST /api/dag/defs rejects the draft; switching JSON → 画布 is
// blocked while the text does not parse.
// The memory estimate is envelope metadata next to `spec`, edited in its own
// field (definitionEnvelope.js): an emptied field is an explicit clear.

import { Alert, Button, Drawer, Form, Input, Segmented, Space, Typography } from 'antd';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useMessage } from '../ui/appMessage.js';
import { MONO_VAR } from '../ui/mono.js';
import { CanvasEditor } from './editor/canvasEditor.jsx';
import { parseSpecDraft, problemsFromApiError, validateSpec } from './specValidate.js';
import { CatalogConflict } from './catalog/conflict.jsx';
import { estimateInputValue, fmtBytes, parseEstimateInput } from './definitionEnvelope.js';

const { Text } = Typography;
const { TextArea } = Input;

const EXAMPLE = `{
  "name": "示例工作流",
  "max_concurrency": 4,
  "description": "可选：一段描述",
  "steps": [
    { "name": "fetch", "kind": { "type": "binary", "resource": "tool" } },
    { "name": "review", "depends_on": ["fetch"], "kind": { "type": "agent", "prompt": "review the artifacts" } }
  ]
}`;

const EXAMPLE_SPEC = JSON.parse(EXAMPLE);

/// DefEditor — controlled drawer, two edit modes: 画布 (visual canvas,
/// default) and JSON (textarea power mode). The canvas maintains a spec
/// draft (object) in this component; the JSON mode edits text that parses
/// back into the same draft. onSave(spec, estimateBytes): null means "no
/// constraint" (key omitted) — an emptied field is an explicit clear. A
/// rejected save keeps the drawer open with problems rendered.
export function DefEditor({ open, def, saving, onClose, onSave }) {
  const msg = useMessage();
  const source = useRef(def);
  source.current = def;
  const recordId = def?.id || 'new';
  const [mode, setMode] = useState('canvas');
  const [draft, setDraft] = useState(EXAMPLE_SPEC);
  const [text, setText] = useState(EXAMPLE);
  const [problems, setProblems] = useState([]);
  const [conflict, setConflict] = useState(null);
  const [positions, setPositions] = useState({});
  const [canvasKey, setCanvasKey] = useState(0);
  const [estimateText, setEstimateText] = useState('');

  // (Re)load on open: def.spec when editing, the shipped example otherwise.
  // canvasKey bump remounts CanvasEditor so the fresh draft is the base.
  useEffect(() => {
    if (!open) {
      return;
    }
    const base = source.current?.spec || EXAMPLE_SPEC;
    setDraft(base);
    setText(JSON.stringify(base, null, 2));
    setMode('canvas');
    setProblems([]);
    setConflict(null);
    setPositions({});
    setEstimateText(estimateInputValue(source.current));
    setCanvasKey((k) => k + 1);
  }, [open, recordId]);

  // Red dots + toolbar badge stay live while the canvas edits the draft.
  const liveProblems = useMemo(
    () => (draft && typeof draft === 'object' && !Array.isArray(draft) ? validateSpec(draft) : []),
    [draft],
  );

  // The estimate field is validated live: its error joins the problem list
  // on submit and the hint under the field shows the human-readable size.
  const estimate = useMemo(() => parseEstimateInput(estimateText), [estimateText]);

  /// 画布 → JSON serializes the draft; JSON → 画布 parses the text back and
  /// REFUSES to switch while it does not parse (problems + warning).
  const switchMode = (m) => {
    if (m === mode) {
      return;
    }
    if (m === 'json') {
      setText(JSON.stringify(draft, null, 2));
      setMode('json');
      return;
    }
    const parsed = parseSpecDraft(text);
    if (parsed.error) {
      setProblems([parsed.error]);
      msg.warning('JSON 有误，请先修正后再切换');
      return;
    }
    setDraft(parsed.spec);
    setCanvasKey((k) => k + 1);
    setMode('canvas');
    setProblems([]);
  };

  /// Typing keeps BOTH views coherent: text holds the raw input, draft the
  /// last parse (null while the text is broken).
  const onTextAreaChange = (e) => {
    const v = e.target.value;
    setText(v);
    const parsed = parseSpecDraft(v);
    setDraft(parsed.error ? null : parsed.spec);
  };

  const submit = async () => {
    setConflict(null);
    let specForSave;
    if (mode === 'json') {
      const parsed = parseSpecDraft(text);
      if (parsed.error) {
        setProblems([parsed.error]);
        return;
      }
      specForSave = parsed.spec;
    } else {
      specForSave = draft;
    }
    const local = validateSpec(specForSave);
    if (local.length || estimate.error) {
      setProblems(estimate.error ? [...local, estimate.error] : local);
      return;
    }
    try {
      await onSave(specForSave, estimate.bytes);
      setProblems([]); // parent closes the drawer on success
    } catch (e) {
      setConflict(e.body?.details?.url ? e : null);
      setProblems(problemsFromApiError(e));
    }
  };

  return (
    <Drawer
      title={def ? '编辑工作流定义' : '新建工作流定义'}
      open={open}
      onClose={() => { if (!saving) onClose(); }}
      size="100%"
      destroyOnHidden
      footer={
        <Space style={{ float: 'right' }}>
          <Button disabled={saving} onClick={onClose}>取消</Button>
          <EditButton type="primary" loading={saving} onClick={submit}>
            保存
          </EditButton>
        </Space>
      }
    >
      <Space orientation="vertical" size={12} style={{ width: '100%' }}>
        <Text type="secondary">
          spec 为 JSON：name / description? / steps[]，每个 step 为 name、depends_on[]、kind{' '}
          {'{type: "agent"|"binary", ...}'}。步骤名须为小写 slug。
        </Text>
        <Space orientation="vertical" size={4} style={{ width: '100%' }}>
          <Text>内存预估（字节）</Text>
          <Input
            disabled={saving}
            aria-label="dag-def-memory-estimate"
            inputMode="numeric"
            value={estimateText}
            onChange={(e) => setEstimateText(e.target.value)}
            placeholder="留空 = 不约束"
            style={{ fontFamily: MONO_VAR, fontSize: 12 }}
          />
          <Text type={estimate.error ? 'danger' : 'secondary'} style={{ fontSize: 12 }}>
            {estimate.error || (estimate.bytes === null
              ? '留空 = 不约束；保存即清除已声明的预估'
              : '≈ ' + fmtBytes(estimate.bytes) + ' · 受理时作为节点选点的硬约束；留空保存即清除')}
          </Text>
        </Space>
        <Segmented
          disabled={saving}
          value={mode}
          onChange={(m) => switchMode(m)}
          options={[
            { label: '画布', value: 'canvas' },
            { label: 'JSON', value: 'json' },
          ]}
        />
        {mode === 'canvas' ? (
          <div inert={saving ? '' : undefined}>
          <CanvasEditor
            key={canvasKey}
            spec={draft || EXAMPLE_SPEC}
            problems={liveProblems}
            positions={positions}
            onPositionsChange={setPositions}
            onSpecChange={setDraft}
          />
          </div>
        ) : (
          <Form layout="vertical">
            <Form.Item label="spec (JSON)" validateStatus={problems.length ? 'error' : undefined}>
              <TextArea
                disabled={saving}
                rows={18}
                value={text}
                spellCheck={false}
                onChange={onTextAreaChange}
                placeholder="粘贴或编辑工作流 JSON"
                style={{ fontFamily: MONO_VAR, fontSize: 12 }}
              />
            </Form.Item>
          </Form>
        )}
        <CatalogConflict error={conflict} />
        {problems.length && !conflict ? (
          <Alert
            type="error"
            title="spec 校验未通过"
            description={
              <ul style={{ margin: 0, paddingLeft: 18 }}>
                {problems.map((p, i) => (
                  <li key={i}>{p}</li>
                ))}
              </ul>
            }
          />
        ) : null}
      </Space>
    </Drawer>
  );
}
