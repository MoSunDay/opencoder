// chat/chatWelcome.jsx — TUI 风格的空白态欢迎舞台（展示 Operator 身份/家目录/eBPF 隔离摘要与 root 安全警告，纯函数无 class）。
import { canUseNode } from '../fleet/model.js';
import {
  formatOperatorEgressSummary,
  formatOperatorHeaderLine,
} from './operatorIdentity.js';
import { shortModelName } from './sessionStatus.js';
import { MONO_VAR } from '../ui/mono.js';
import './chatWelcome.css';

const DESKTOP_SHORTCUTS = [
  { key: 'Enter', desc: '发送 · 运行中追加转向' },
  { key: 'Shift+Enter', desc: '多行换行' },
  { key: 'Tab', desc: '运行中排队' },
  { key: 'Esc × 2', desc: '中断当前执行' },
  { key: 'Ctrl+T', desc: '切换 act / plan' },
  { key: 'Shift+Tab', desc: '保留计划并执行' },
];

const QUICK_STARTERS = [
  { cmd: '/plan', label: '/plan', desc: '先探索规划', kind: 'agent', value: 'plan' },
  { cmd: '/config', label: '/config', desc: '生成参数', kind: 'config' },
  { cmd: '/skill', label: '/skill', desc: '技能目录', kind: 'skillmenu' },
  { cmd: '/mcp', label: '/mcp', desc: 'MCP 工具', kind: 'mcp' },
];

export function ChatWelcome({
  nodes = [],
  nodeSel = null,
  selectedOperator = null,
  nodeReady = false,
  modeKind = 'operator',
  sessionAgent = 'act',
  selectedAgent = null,
  activeModel = '',
  dialogSel = null,
  narrow = false,
  canEdit = true,
  onSelectNode,
  onQuickCommand,
}) {
  if (dialogSel) {
    return (
      <div className="oc-chat-welcome oc-chat-welcome--compact">
        <div className="oc-chat-welcome-caption">该对话暂无消息，输入提示词开始</div>
      </div>
    );
  }

  const usableNodes = (Array.isArray(nodes) ? nodes : []).filter(
    (node) => node && node.id && canUseNode(nodes, node.id, modeKind),
  );
  const currentNode = (Array.isArray(nodes) ? nodes : []).find((n) => n && n.id === nodeSel);
  const nodeLabel = currentNode?.name || nodeSel || '';
  const tone = modeKind === 'agent' ? 'agent' : (sessionAgent === 'plan' ? 'plan' : 'act');

  if (!nodeSel) {
    return (
      <div className="oc-chat-welcome">
        <div className="oc-chat-welcome-glyph oc-chat-welcome-glyph--idle" aria-hidden="true">❯</div>
        <div className="oc-chat-welcome-title">请先选择执行节点</div>
        <p className="oc-chat-welcome-sub">选中节点后输入提示词，即新建对话</p>
        {usableNodes.length > 0 ? (
          <div className="oc-chat-welcome-nodes" role="group" aria-label="快速选择执行节点">
            {usableNodes.map((node) => (
              <button
                key={node.id}
                type="button"
                className="oc-chat-node-pill"
                onClick={() => onSelectNode?.(node.id)}
              >
                <span className="oc-chat-node-pill-dot" aria-hidden="true" />
                <span className="oc-chat-node-pill-name">{node.name || node.id}</span>
              </button>
            ))}
          </div>
        ) : (
          <div className="oc-chat-welcome-caption">当前没有在线且就绪的执行节点</div>
        )}
      </div>
    );
  }

  const identityHeader = selectedOperator
    ? formatOperatorHeaderLine(selectedOperator, nodeLabel)
    : nodeLabel;
  const contextMeta = [
    identityHeader,
    sessionAgent || (modeKind === 'agent' ? '未选 Agent' : 'act'),
    shortModelName(activeModel),
  ].filter(Boolean).join(' · ');
  const homeDir = selectedOperator?.home_dir || (selectedOperator?.role === 'root' ? '/root' : '');
  const egressSummary = selectedOperator ? formatOperatorEgressSummary(selectedOperator) : '';
  const pathGrantCount = selectedOperator?.path_grant_count || 0;
  const isRootOperator = Boolean(selectedOperator && selectedOperator.role === 'root');

  return (
    <div className="oc-chat-welcome">
      <div className={`oc-chat-welcome-glyph oc-chat-welcome-glyph--${tone}`} aria-hidden="true">❯</div>
      <div className="oc-chat-welcome-title">输入任务即可开始对话</div>
      <div className="oc-chat-welcome-context" style={{ fontFamily: MONO_VAR }}>
        <span className={`oc-chat-welcome-dot oc-chat-welcome-dot--${nodeReady ? tone : 'off'}`} aria-hidden="true" />
        <span>{contextMeta}</span>
      </div>

      {selectedOperator ? (
        <div className="oc-chat-welcome-identity" style={{ fontFamily: MONO_VAR }}>
          {homeDir ? <span className="oc-chat-welcome-id-item">HOME {homeDir}</span> : null}
          {egressSummary ? <span className="oc-chat-welcome-id-item">{egressSummary}</span> : null}
          {pathGrantCount > 0 ? <span className="oc-chat-welcome-id-item">额外目录 {pathGrantCount} 处</span> : null}
        </div>
      ) : null}

      {isRootOperator ? (
        <div className="oc-chat-welcome-root-warn" role="alert">
          当前为节点 root 无限制身份，所有命令直接作用于宿主机
        </div>
      ) : null}

      {!canEdit && selectedOperator ? (
        <div className="oc-chat-welcome-readonly">
          只读模式 · 当前查看 {identityHeader}（无权发送新指令）
        </div>
      ) : null}

      {narrow && modeKind === 'agent' && selectedAgent?.description ? (
        <p className="oc-chat-welcome-sub">{selectedAgent.description}</p>
      ) : (
        <p className="oc-chat-welcome-sub">提交首条提示词后自动创建会话，支持 / 命令、$ 技能、@ Agent 与 # 文件引用</p>
      )}

      {!narrow ? (
        <div className="oc-chat-welcome-keys" aria-label="TUI 快捷操作说明">
          {DESKTOP_SHORTCUTS.map((item) => (
            <div key={item.key} className="oc-chat-welcome-key-row">
              <kbd className="oc-chat-kbd" style={{ fontFamily: MONO_VAR }}>{item.key}</kbd>
              <span>{item.desc}</span>
            </div>
          ))}
        </div>
      ) : null}

      {canEdit && nodeReady && modeKind !== 'agent' ? (
        <div className="oc-chat-welcome-starters" role="group" aria-label="常用命令">
          {QUICK_STARTERS.map((entry) => (
            <button
              key={entry.cmd}
              type="button"
              className="oc-chat-starter-chip"
              onClick={() => onQuickCommand?.(entry)}
            >
              <span className="oc-chat-starter-cmd" style={{ fontFamily: MONO_VAR }}>{entry.label}</span>
              <span className="oc-chat-starter-desc">{entry.desc}</span>
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}
