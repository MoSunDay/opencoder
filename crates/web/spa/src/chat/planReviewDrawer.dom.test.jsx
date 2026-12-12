// @vitest-environment jsdom
import '../test/setup-dom.js';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { PlanReviewDrawer } from './planReviewDrawer.jsx';
import { setState } from '../store.js';
import { apiGet } from '../api.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn() }));

const sampleTurns = [
  { kind: 'text', role: 'user', text: '设计工作区审阅抽屉' },
  {
    kind: 'steps',
    calls: [
      {
        kind: 'tool',
        name: 'edit_file',
        input: JSON.stringify({ path: 'crates/web/src/api_workspace.rs' }),
        output: 'added resolve_workspace_file',
        isError: false,
      },
    ],
  },
  {
    kind: 'text',
    role: 'assistant',
    text: '## 实施计划\n\n1. 新增只读工作区文件接口\n2. 渲染审阅抽屉',
  },
];

beforeEach(() => {
  vi.resetAllMocks();
  setState({ identity: { name: 'editor', role: 'editor' } });
  apiGet.mockResolvedValue({
    path: 'crates/web/src/api_workspace.rs',
    content: 'pub fn list_files() {}',
    bytes: 22,
    truncated: false,
  });
});

describe('PlanReviewDrawer', () => {
  it('renders Plan markdown and arms /act_clear_context when confirming in idle plan mode', async () => {
    const onClose = vi.fn();
    const onConfirmPlanClear = vi.fn();
    render(
      <PlanReviewDrawer
        open
        nodeId="node-1"
        sessionId="sess-1"
        sessionAgent="plan"
        busy={false}
        liveSubagents={0}
        turns={sampleTurns}
        workspaceFiles={['README.md', 'crates/web/src/api_workspace.rs']}
        onClose={onClose}
        onInsertPath={vi.fn()}
        onConfirmPlanClear={onConfirmPlanClear}
      />,
    );

    expect(await screen.findByText('实施计划')).toBeTruthy();
    const confirmBtn = screen.getByRole('button', { name: '确认计划并清空上下文执行' });
    expect(confirmBtn.disabled).toBe(false);
    fireEvent.click(confirmBtn);
    expect(onClose).toHaveBeenCalled();
    expect(onConfirmPlanClear).toHaveBeenCalled();
  });

  it('expands tool changes, previews read-only workspace file, handles error+retry, and inserts path', async () => {
    let failOnce = true;
    apiGet.mockImplementation(async () => {
      if (failOnce) {
        failOnce = false;
        throw new Error('path escapes workspace root');
      }
      return {
        path: 'crates/web/src/api_workspace.rs',
        content: 'pub fn list_files() {}',
        bytes: 22,
        truncated: true,
      };
    });

    const onInsertPath = vi.fn();
    render(
      <PlanReviewDrawer
        open
        nodeId="node-1"
        sessionId="sess-1"
        sessionAgent="act"
        busy={false}
        liveSubagents={0}
        turns={sampleTurns}
        workspaceFiles={['crates/web/src/api_workspace.rs']}
        onClose={vi.fn()}
        onInsertPath={onInsertPath}
        onConfirmPlanClear={vi.fn()}
      />,
    );

    // Non-plan mode disables confirm plan clear button with clear reason
    const confirmBtn = screen.getByRole('button', { name: '确认计划并清空上下文执行' });
    expect(confirmBtn.disabled).toBe(true);

    fireEvent.click(screen.getByRole('tab', { name: /修改摘要 \(1\)/ }));
    fireEvent.click(await screen.findByText('crates/web/src/api_workspace.rs'));
    fireEvent.click(await screen.findByRole('button', { name: '预览文件' }));

    expect(await screen.findByText('path escapes workspace root')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /重\s*试/ }));
    expect(await screen.findByText('pub fn list_files() {}')).toBeTruthy();
    expect(screen.getByText('已截断')).toBeTruthy();

    fireEvent.click(screen.getAllByRole('button', { name: '插入路径' })[0]);
    expect(onInsertPath).toHaveBeenCalledWith('crates/web/src/api_workspace.rs');
  });

  it('disables confirm action for read-only viewer role', () => {
    setState({ identity: { name: 'viewer', role: 'viewer' } });
    render(
      <PlanReviewDrawer
        open
        nodeId="node-1"
        sessionId="sess-1"
        sessionAgent="plan"
        busy={false}
        liveSubagents={0}
        turns={sampleTurns}
        workspaceFiles={[]}
        onClose={vi.fn()}
      />,
    );
    expect(screen.getByRole('button', { name: '确认计划并清空上下文执行' }).disabled).toBe(true);
    expect(screen.getByText('只读模式不可执行计划')).toBeTruthy();
  });
});
