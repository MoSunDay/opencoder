// @vitest-environment jsdom
import '../test/setup-dom.js';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ChatPanel } from '../chat.jsx';
import { MODE_BUSY_FLASH } from './sessionGates.js';
import { NARROW_SCREEN_QUERY } from '../ui/useMediaQuery.js';
import { setState } from '../store.js';
import { apiGet, apiPost } from '../api.js';
import { openStream } from '../sse.js';

vi.mock('../api.js', () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPatch: vi.fn(), apiDel: vi.fn(), authFetch: vi.fn() }));
vi.mock('../sse.js', () => ({ openStream: vi.fn(() => ({ abort: vi.fn() })) }));

function installNarrow(isNarrow) {
  return vi.spyOn(window, 'matchMedia').mockImplementation((query) => ({
    matches: isNarrow && query === NARROW_SCREEN_QUERY,
    media: query,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  }));
}

const nodes = [{ id: 'n1', name: 'n1', online: true, kinds: ['operator', 'agent'], snapshot: { ready: true } }];
const skills = [{ name: 'debug', description: '排查日志', enabled: false }];
const agents = [{ name: 'writer', description: '文档写手', primary: true }];
const workspaceFiles = ['crates/web/src/lib.rs'];

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  setState({ nodes: [], identity: { name: 'editor', role: 'editor' } });
  apiGet.mockImplementation(async (path) => {
    if (path === '/api/nodes') return { nodes };
    if (path.startsWith('/api/nodes/n1/dialogs')) return { dialogs: [{ session_id: 's1', title: '运行会话' }] };
    if (path === '/api/sessions/s1') return { draining: true, meta: { agent: 'act' }, messages: [] };
    if (path.endsWith('/seq')) return { seq: 1 };
    if (path.startsWith('/api/skills')) return { skills };
    if (path === '/api/agents') return { agents };
    if (path.startsWith('/api/workspace/files')) return { files: workspaceFiles };
    if (path.startsWith('/api/config')) return { modes: { shared: {}, act: {}, plan: {} } };
    return {};
  });
  apiPost.mockResolvedValue({ ok: true });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('MobileComposerActions & Bottom Sheet command picker', () => {
  it('mobile: renders quick action chips, toggles act/plan, inserts $skill and #file, picks @agent and /config via Bottom Sheet', async () => {
    installNarrow(true);
    const { container } = render(<ChatPanel />);
    const input = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input.disabled).toBe(false));

    expect(screen.getByRole('toolbar', { name: '快捷操作' })).toBeTruthy();

    // 1-tap act <-> plan chip toggles mode cleanly when idle.
    const toggleBtn = screen.getByRole('button', { name: '切换 act 或 plan' });
    expect(toggleBtn.textContent).toContain('act');
    fireEvent.click(toggleBtn);
    await waitFor(() => expect(toggleBtn.textContent).toContain('plan'));

    // Tap $ 技能 chip -> Bottom Sheet opens -> search & tap $debug -> inserts `$debug ` into composer.
    fireEvent.click(screen.getByRole('button', { name: '打开技能选择器' }));
    const skillSheet = await screen.findByRole('dialog');
    expect(skillSheet.closest('.ant-drawer').className).toContain('oc-chat-command-sheet');
    fireEvent.change(within(skillSheet).getByLabelText('搜索命令、技能或 Agent'), { target: { value: 'deb' } });
    fireEvent.click(within(skillSheet).getByRole('button', { name: /\$debug/ }));
    await waitFor(() => expect(input.value).toBe('$debug '));

    // Tap # 文件 chip -> Bottom Sheet opens -> pick file -> inserts relative path.
    fireEvent.click(screen.getByRole('button', { name: '打开工作区文件选择器' }));
    const fileSheet = await screen.findByRole('dialog');
    fireEvent.click(within(fileSheet).getByRole('button', { name: /crates\/web\/src\/lib\.rs/ }));
    await waitFor(() => expect(input.value).toBe('$debug crates/web/src/lib.rs '));

    // Tap @ Agent chip -> pick @writer -> stages writer agent.
    fireEvent.click(screen.getByRole('button', { name: '打开 Agent 选择器' }));
    const agentSheet = await screen.findByRole('dialog');
    fireEvent.click(within(agentSheet).getByRole('button', { name: /@writer/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: '会话快捷设置' }).textContent).toContain('writer'));

    // Tap / 命令 chip -> pick /config -> opens ConfigEnvDrawer.
    fireEvent.click(screen.getByRole('button', { name: '打开命令选择器' }));
    const cmdSheet = await screen.findByRole('dialog');
    fireEvent.click(within(cmdSheet).getByRole('button', { name: /\/config/ }));
    expect(await screen.findByText('会话配置与命名环境')).toBeTruthy();
  });

  it('mobile: typing / opens the Bottom Sheet picker and busy gate refuses act/plan or @agent switches with MODE_BUSY_FLASH', async () => {
    installNarrow(true);
    openStream.mockReturnValue({ abort: vi.fn() });
    const onNotice = vi.fn();
    const { container } = render(<ChatPanel onNotice={onNotice} />);
    await waitFor(() => expect(screen.getByRole('button', { name: /^会话 \d+$/ }).textContent).toBe('会话 1'));

    // Open running session s1 so busy === true.
    fireEvent.click(screen.getByRole('button', { name: /^会话 \d+$/ }));
    const navDrawer = await screen.findByRole('dialog');
    fireEvent.click(within(navDrawer).getByText('运行会话'));
    await waitFor(() => expect(openStream).toHaveBeenCalledTimes(1));

    // Busy gate refuses 1-tap act/plan chip.
    fireEvent.click(screen.getByRole('button', { name: '切换 act 或 plan' }));
    expect(onNotice).toHaveBeenCalledWith(expect.objectContaining({ text: MODE_BUSY_FLASH }));

    // Typing /comp in composer shows non-focus-stealing inline suggestion strip without opening a Drawer.
    const input = container.querySelector('textarea.ant-sender-input');
    fireEvent.change(input, { target: { value: '/comp' } });
    const strip = await screen.findByRole('listbox', { name: '移动端命令补全' });
    expect(within(strip).getByRole('option', { name: /\/compact/ })).toBeTruthy();
    expect(screen.queryByRole('dialog')).toBeNull();

    // Tapping "展开全部命令面板" promotes inline completion to the full Bottom Sheet.
    fireEvent.click(screen.getByRole('button', { name: '展开全部命令面板' }));
    const sheet = await screen.findByRole('dialog');
    expect(sheet.closest('.ant-drawer').className).toContain('oc-chat-command-sheet');
    expect(within(sheet).getByRole('button', { name: /\/compact/ })).toBeTruthy();
  });

  it('desktop: keeps floating oc-chat-command-menu and omits mobile quick bar', async () => {
    installNarrow(false);
    const { container } = render(<ChatPanel />);
    const input = container.querySelector('textarea.ant-sender-input');
    await waitFor(() => expect(input.disabled).toBe(false));

    expect(screen.queryByRole('toolbar', { name: '快捷操作' })).toBeNull();
    fireEvent.change(input, { target: { value: '/comp' } });
    await waitFor(() => expect(container.querySelector('.oc-chat-command-menu .oc-chat-command-row[data-cmd="/compact"]')).toBeTruthy());
    expect(screen.queryByRole('dialog')).toBeNull();
  });
});
