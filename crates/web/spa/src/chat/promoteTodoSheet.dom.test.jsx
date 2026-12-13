// @vitest-environment jsdom
import '../test/setup-dom.js';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { buildChatDeepLink, parseChatDeepLink, stripChatDeepLink } from './chatDeepLink.js';
import { PromoteTodoSheet, deriveTodoDefaults } from './promoteTodoSheet.jsx';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn() }));

const sampleOverview = {
  goals: [
    {
      id: 'pg-1',
      title: 'Web 移动端适配',
      initiatives: [
        { id: 'pi-1', title: '04 · 提需求工作流' },
        { id: 'pi-2', title: '05 · 长对话体验' },
      ],
    },
  ],
};

beforeEach(() => {
  vi.resetAllMocks();
  setState({ identity: { name: 'editor', role: 'editor' } });
  apiGet.mockResolvedValue(sampleOverview);
  apiPost.mockResolvedValue({ id: 'pt-new-1', title: '修复移动端截图上传' });
});

afterEach(() => {
  cleanup();
});

describe('chatDeepLink whitelist & builder', () => {
  it('parses valid ?page=chat deep links and rejects unsafe or conflicting links', () => {
    expect(parseChatDeepLink('?page=chat&node=node-04&mode=agent&new=1')).toEqual({
      page: 'chat',
      node: 'node-04',
      mode: 'agent',
      isNew: true,
    });
    // Unsafe node id or mode gets dropped cleanly.
    expect(parseChatDeepLink('?page=chat&node=bad%20id/..&mode=evil')).toEqual({
      page: 'chat',
      node: null,
      mode: null,
      isNew: false,
    });
    // Non-chat pages or existing execution/project/brain deep links never collide.
    expect(parseChatDeepLink('?page=nodes')).toBeNull();
    expect(parseChatDeepLink('?page=chat&execution=exec-1')).toBeNull();
    expect(parseChatDeepLink('?page=chat', '#project=pg-1')).toBeNull();
    expect(parseChatDeepLink('?page=chat&brain_run=r1')).toBeNull();

    const url = buildChatDeepLink({ origin: 'http://192.168.31.159:8091', pathname: '/', nodeId: 'node-04', modeKind: 'operator', isNew: true });
    expect(url).toBe('http://192.168.31.159:8091/agent#chat?node=node-04&mode=operator&new=1');
    expect(stripChatDeepLink(url)).toBe('/agent');
  });
});

describe('PromoteTodoSheet', () => {
  it('prefills title/draft, creates a TODO under selected initiative, and copies shareable deep link', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const onNotice = vi.fn();

    render(
      <PromoteTodoSheet
        open
        nodeId="node-04"
        modeKind="operator"
        sessionAgent="plan"
        draftText={'# 修复移动端截图上传\n支持 8MiB 自动压缩'}
        turns={[]}
        onClose={vi.fn()}
        onNotice={onNotice}
      />,
    );

    const titleInput = await screen.findByLabelText('TODO 标题');
    expect(titleInput.value).toBe('修复移动端截图上传');
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith('/api/project/overview'));

    fireEvent.click(screen.getByRole('button', { name: '创建 TODO' }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith('/api/project/todos', {
      title: '修复移动端截图上传',
      draft: '# 修复移动端截图上传\n支持 8MiB 自动压缩',
      initiative_id: 'pi-1',
      agent: 'plan',
    }));
    expect(await screen.findByText(/TODO 已创建 \(pt-new-1\)/)).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: '复制直达深链' }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringContaining('/agent#chat?node=node-04&mode=operator&new=1')));
  });

  it('surfaces real overview load error with retry and falls back to latest turn text when draft is empty', async () => {
    let failOnce = true;
    apiGet.mockImplementation(async () => {
      if (failOnce) {
        failOnce = false;
        throw new Error('project service offline');
      }
      return sampleOverview;
    });

    expect(deriveTodoDefaults('', [{ kind: 'text', role: 'user', text: '补齐手机端快捷入口' }]))
      .toEqual({ title: '补齐手机端快捷入口', draft: '补齐手机端快捷入口' });

    render(
      <PromoteTodoSheet
        open
        nodeId="node-04"
        draftText=""
        turns={[{ kind: 'text', role: 'user', text: '补齐手机端快捷入口' }]}
        onClose={vi.fn()}
      />,
    );

    expect(await screen.findByText('project service offline')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /重\s*试/ }));
    await waitFor(() => expect(screen.queryByText('project service offline')).toBeNull());
  });
});
