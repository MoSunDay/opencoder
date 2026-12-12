// shell/shellNavContext.jsx — 移动端沉浸式会话页与壳层导航之间的轻量上下文（无 class）。
//
// 仅在窄屏 chat 页隐藏平台顶栏与二级移动导航时，将「切换页面」、连接状态、
// 当前身份与退出入口收纳至会话左侧抽屉顶部折叠区，保证所有平台功能零丢失。
import { createContext, useContext } from 'react';
import { Badge, Button, Collapse, Space, Tag, Typography } from 'antd';
import { useStore } from '../store.js';

const { Text } = Typography;

const CONN_BADGE = {
  ok: { status: 'success', text: '已连接' },
  fail: { status: 'error', text: '连接断开' },
  init: { status: 'default', text: '未连接' },
};

const ROLE_LABELS = { admin: '管理员', editor: '可编辑', viewer: '只读' };

export const ShellNavContext = createContext(null);

export function useShellNav() {
  return useContext(ShellNavContext);
}

export function MobileDrawerPlatformNav({ onClose }) {
  const nav = useShellNav();
  const { conn, identity, base } = useStore();
  if (!nav || !Array.isArray(nav.categories) || nav.categories.length === 0) {
    return null;
  }
  const b = CONN_BADGE[conn] || CONN_BADGE.init;
  const roleLabel = identity && (ROLE_LABELS[identity.role] || identity.role);

  const navigate = (pageKey) => {
    onClose?.();
    nav.onNavigate?.(pageKey);
  };

  return (
    <div className="oc-chat-drawer-nav">
      <Collapse
        ghost
        size="small"
        items={[
          {
            key: 'platform-nav',
            label: (
              <span className="oc-chat-drawer-nav-summary">
                <span>切换页面</span>
                <Badge status={b.status} text={b.text} />
              </span>
            ),
            children: (
              <Space orientation="vertical" size={8} style={{ width: '100%' }}>
                <div className="oc-chat-drawer-nav-meta">
                  <Space size={6} wrap>
                    {identity ? <Tag style={{ marginInlineEnd: 0 }}>{identity.name}{roleLabel ? ` (${roleLabel})` : ''}</Tag> : null}
                    <Text type="secondary" style={{ fontSize: 12 }}>{base || '同源'}</Text>
                  </Space>
                  {nav.authEnabled !== false && nav.onLogout ? (
                    <Button size="small" type="text" onClick={() => { onClose?.(); nav.onLogout(); }}>退出</Button>
                  ) : null}
                </div>
                {nav.categories.map((cat) => (
                  <div key={cat.key} className="oc-chat-drawer-nav-group">
                    <Text type="secondary" style={{ fontSize: 11 }}>{cat.label}</Text>
                    <div className="oc-chat-drawer-nav-items">
                      {cat.items.map((item) => {
                        const active = item.page === nav.shownPage;
                        return (
                          <Button
                            key={item.page}
                            size="small"
                            type={active ? 'primary' : 'default'}
                            aria-current={active ? 'page' : undefined}
                            onClick={() => navigate(item.page)}
                          >
                            {item.menu}
                          </Button>
                        );
                      })}
                    </div>
                  </div>
                ))}
              </Space>
            ),
          },
        ]}
      />
    </div>
  );
}
