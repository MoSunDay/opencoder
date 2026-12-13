import { describe, expect, it } from 'vitest';
import { ALL_PAGES } from '../nav.js';
import {
  buildPageHref,
  CATEGORY_PATHS,
  hashRouteToken,
  PAGE_ROUTES,
  parseCategoryRoute,
  splitBaseAndCategory,
} from './router.js';
import { buildChatDeepLink, parseChatDeepLink, stripChatDeepLink, withChatFullscreen } from '../chat/chatDeepLink.js';
import { linkedPage } from '../fleet/navigation/links.js';
import { urlCredential } from '../urlCredential.js';

describe('shell/router.js category paths and # subroutes', () => {
  it('covers every registered page in ALL_PAGES without drift', () => {
    expect(Object.keys(PAGE_ROUTES).sort()).toEqual([...ALL_PAGES].sort());
    expect(CATEGORY_PATHS).toEqual({
      project: '/project',
      agent: '/agent',
      ontology: '/ontology',
      admin: '/admin',
    });
  });

  it('splits root and reverse-proxy prefixed paths cleanly', () => {
    expect(splitBaseAndCategory('/')).toEqual({ basePrefix: '', category: null });
    expect(splitBaseAndCategory('/project')).toEqual({ basePrefix: '', category: 'project' });
    expect(splitBaseAndCategory('/agent/')).toEqual({ basePrefix: '', category: 'agent' });
    expect(splitBaseAndCategory('/console/ontology')).toEqual({ basePrefix: '/console', category: 'ontology' });
    expect(splitBaseAndCategory('/console/admin/')).toEqual({ basePrefix: '/console', category: 'admin' });
    expect(splitBaseAndCategory('/console/')).toEqual({ basePrefix: '/console', category: null });
  });

  it('parses category paths and # subroutes including /agent#chat', () => {
    expect(parseCategoryRoute('/', '')).toBeNull();
    expect(parseCategoryRoute('/project', '')).toBe('project');
    expect(parseCategoryRoute('/project', '#tags')).toBe('projectTags');
    expect(parseCategoryRoute('/agent', '')).toBe('brain');
    expect(parseCategoryRoute('/agent', '#chat')).toBe('chat');
    expect(parseCategoryRoute('/agent', '#chat?node=node04&mode=operator&new=1')).toBe('chat');
    expect(parseCategoryRoute('/agent', '#dag')).toBe('dag');
    expect(parseCategoryRoute('/agent', '#topics')).toBe('topics');
    expect(parseCategoryRoute('/ontology', '')).toBe('ontologyGraph');
    expect(parseCategoryRoute('/ontology', '#entities')).toBe('ontologyEntities');
    expect(parseCategoryRoute('/ontology', '#freshness')).toBe('ontologyFreshness');
    expect(parseCategoryRoute('/admin', '')).toBe('nodes');
    expect(parseCategoryRoute('/admin', '#users')).toBe('users');
    expect(hashRouteToken('#project=pg-123')).toBe('');
    expect(hashRouteToken('#chat?node=n1')).toBe('chat');
  });

  it('builds canonical hrefs preserving reverse-proxy prefix and clearing stale deep links', () => {
    expect(buildPageHref('project', 'http://192.168.31.159:8091/')).toBe('/project');
    expect(buildPageHref('projectTags', 'http://192.168.31.159:8091/project')).toBe('/project#tags');
    expect(buildPageHref('chat', 'http://192.168.31.159:8091/project#project=pg-1')).toBe('/agent#chat');
    expect(buildPageHref('brain', 'http://192.168.31.159:8091/agent#chat?node=n1')).toBe('/agent');
    expect(buildPageHref('ontologyEntities', 'http://192.168.31.159:8091/agent#chat')).toBe('/ontology#entities');
    expect(buildPageHref('nodes', 'http://192.168.31.159:8091/ontology')).toBe('/admin');
    expect(buildPageHref('users', 'http://192.168.31.159:8091/admin')).toBe('/admin#users');
    expect(buildPageHref('chat', 'https://proxy.example/console/project#project=p1')).toBe('/console/agent#chat');
  });

  it('supports /agent#chat parameter routing, legacy ?page=chat, and credential scrubbing', () => {
    expect(parseChatDeepLink('', '#chat', '/agent')).toMatchObject({
      page: 'chat', node: null, mode: null, isNew: false,
    });
    expect(parseChatDeepLink('', '#chat?node=node04&mode=operator&new=1&session=s1', '/agent')).toMatchObject({
      page: 'chat', node: 'node04', mode: 'operator', isNew: true, session: 's1',
    });
    expect(parseChatDeepLink('', '#chat&node=node-a&mode=agent&new=true', '/agent')).toMatchObject({
      page: 'chat', node: 'node-a', mode: 'agent', isNew: true,
    });
    expect(parseChatDeepLink('?page=chat&node=node04&mode=operator&new=1', '', '/')).toMatchObject({
      page: 'chat', node: 'node04', mode: 'operator', isNew: true,
    });
    expect(parseChatDeepLink('', '#project=pg-1', '/project')).toBeNull();
    expect(linkedPage('', '#chat?node=node04', '/agent')).toBe('chat');
    expect(linkedPage('', '', '/project')).toBe('project');
    expect(linkedPage('', '#entities', '/ontology')).toBe('ontologyEntities');
    expect(linkedPage('', '#users', '/admin')).toBe('users');
    expect(linkedPage('', '#project=pg-1', '/project')).toBe('project');

    expect(buildChatDeepLink({ origin: 'http://192.168.31.159:8091', pathname: '/project', nodeId: 'node04', modeKind: 'operator', isNew: true }))
      .toBe('http://192.168.31.159:8091/agent#chat?node=node04&mode=operator&new=1');
    expect(stripChatDeepLink('http://192.168.31.159:8091/agent#chat?node=node04')).toBe('/agent');

    // urlCredential scrubs token inside #chat?token=...&node=... cleanly
    const cred = urlCredential('http://192.168.31.159:8091/agent#chat?token=sec123&node=node04');
    expect(cred).toEqual({
      captured: true,
      token: 'sec123',
      base: '',
      clean: '/agent#chat?node=node04',
    });
  });
});
