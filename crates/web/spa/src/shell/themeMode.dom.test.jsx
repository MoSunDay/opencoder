// @vitest-environment jsdom
// Theme mode state: the default, the persisted key, the <html data-theme>
// attribute (the selector tokens.css keys its dark block on), the context
// readers, and the index.html pre-paint script that applies the stored mode
// before the first paint.
import '../test/setup-dom.js';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, render } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_THEME_MODE, THEME_MODES } from '../theme.js';
import {
  THEME_MODE_KEY, ThemeModeContext, applyThemeMode, normalizeThemeMode, useThemeMode, useThemeModeController,
} from './themeMode.js';

/// jsdom resolves import.meta.url to http://, so repo files are located from
/// this module's directory (vite-node injects __dirname) instead of the cwd.
const html = readFileSync(resolve(__dirname, '../../index.html'), 'utf8');
const tokenCss = readFileSync(resolve(__dirname, '../styles/tokens.css'), 'utf8');

/// The dark-block selector straight from the stylesheet: the attribute the
/// code writes must be exactly the one the sheet keys on.
const darkSelector = /(?:^|\n)(:root\[data-theme="dark"\])\s*\{/.exec(tokenCss)?.[1];
/// The first inline (non-module) <script> of index.html = the pre-paint apply.
const prePaintScript = /<script>([\s\S]*?)<\/script>/.exec(html)?.[1];
const htmlElement = () => document.documentElement;
const storedMode = () => localStorage.getItem(THEME_MODE_KEY);

/// Renders the controller behind a button that reports the mode and flips to
/// the other one on click.
function ModeProbe() {
  const [mode, setMode] = useThemeModeController();
  return <button type="button" onClick={() => setMode(mode === 'dark' ? 'light' : 'dark')}>{mode}</button>;
}
const ModeReader = () => <output>{useThemeMode()}</output>;

beforeEach(() => {
  localStorage.clear();
  delete htmlElement().dataset.theme;
});

describe('normalizeThemeMode', () => {
  it('selects dark only for the exact dark string', () => {
    expect(normalizeThemeMode('dark')).toBe('dark');
  });

  it.each([undefined, null, '', 'light', 'Dark', 'DARK', 'blue', 0, 1, {}, []])('falls back to light for %j', (value) => {
    expect(normalizeThemeMode(value)).toBe('light');
  });

  it('normalizes every registered mode to itself', () => {
    expect(THEME_MODES).toEqual(['light', 'dark']);
    expect(DEFAULT_THEME_MODE).toBe('light');
    expect(THEME_MODES.map(normalizeThemeMode)).toEqual(THEME_MODES);
  });
});

describe('applyThemeMode', () => {
  it('writes the attribute the stylesheet keys its dark block on', () => {
    expect(darkSelector).toBeTruthy();
    applyThemeMode('dark');
    expect(htmlElement().dataset.theme).toBe('dark');
    expect(htmlElement().getAttribute('data-theme')).toBe('dark');
    expect(htmlElement().matches(darkSelector)).toBe(true);
    applyThemeMode('light');
    expect(htmlElement().dataset.theme).toBe('light');
    expect(htmlElement().matches(darkSelector)).toBe(false);
  });

  it('normalizes before writing', () => {
    applyThemeMode('blue');
    expect(htmlElement().dataset.theme).toBe('light');
  });

  it('is a no-op without a DOM', () => {
    const saved = globalThis.document;
    Object.defineProperty(globalThis, 'document', { value: undefined, configurable: true, writable: true });
    try {
      expect(() => applyThemeMode('dark')).not.toThrow();
    } finally {
      Object.defineProperty(globalThis, 'document', { value: saved, configurable: true, writable: true });
    }
    expect(htmlElement().dataset.theme).toBeUndefined();
  });
});

describe('useThemeModeController', () => {
  it('starts in light and applies it to <html> without writing storage', () => {
    const view = render(<ModeProbe />);
    expect(view.getByRole('button').textContent).toBe('light');
    expect(htmlElement().dataset.theme).toBe('light');
    expect(storedMode()).toBeNull();
  });

  it('restores a stored dark mode (JSON string) as the attribute', () => {
    localStorage.setItem(THEME_MODE_KEY, JSON.stringify('dark'));
    const view = render(<ModeProbe />);
    expect(view.getByRole('button').textContent).toBe('dark');
    expect(htmlElement().dataset.theme).toBe('dark');
    expect(htmlElement().matches(darkSelector)).toBe(true);
  });

  it('persists a switch as JSON and mirrors it to the attribute, both ways', () => {
    const view = render(<ModeProbe />);
    const button = view.getByRole('button');
    act(() => button.click());
    expect(storedMode()).toBe('"dark"');
    expect(button.textContent).toBe('dark');
    expect(htmlElement().dataset.theme).toBe('dark');
    act(() => button.click());
    expect(storedMode()).toBe('"light"');
    expect(button.textContent).toBe('light');
    expect(htmlElement().dataset.theme).toBe('light');
    // A reload (fresh mount) reads the persisted value back.
    view.unmount();
    delete htmlElement().dataset.theme;
    const reloaded = render(<ModeProbe />);
    expect(reloaded.getByRole('button').textContent).toBe('light');
    reloaded.unmount();
    localStorage.setItem(THEME_MODE_KEY, JSON.stringify('dark'));
    expect(render(<ModeProbe />).getByRole('button').textContent).toBe('dark');
  });

  it('normalizes the value handed to setMode', () => {
    let latest;
    function Setters() {
      const [mode, setMode] = useThemeModeController();
      latest = setMode;
      return <span>{mode}</span>;
    }
    const view = render(<Setters />);
    act(() => latest('blue'));
    expect(view.container.textContent).toBe('light');
    expect(storedMode()).toBe('"light"');
    act(() => latest((previous) => (previous === 'light' ? 'dark' : 'light')));
    expect(view.container.textContent).toBe('dark');
    expect(storedMode()).toBe('"dark"');
  });

  it.each([
    ['a JSON value that is not a mode', JSON.stringify('blue')],
    ['JSON null', 'null'],
    ['a JSON object', '{"mode":"dark"}'],
    ['an empty string', ''],
  ])('falls back to light for %s in storage', (_label, raw) => {
    localStorage.setItem(THEME_MODE_KEY, raw);
    const view = render(<ModeProbe />);
    expect(view.getByRole('button').textContent).toBe('light');
    expect(htmlElement().dataset.theme).toBe('light');
  });

  it('falls back to light for a hand-edited value that is not JSON', () => {
    localStorage.setItem(THEME_MODE_KEY, 'dark'); // missing the JSON quotes
    const errors = vi.spyOn(console, 'error').mockImplementation(() => {});
    try {
      expect(render(<ModeProbe />).getByRole('button').textContent).toBe('light');
      expect(htmlElement().dataset.theme).toBe('light');
      expect(errors).toHaveBeenCalled();
    } finally {
      errors.mockRestore();
    }
  });
});

describe('useThemeMode', () => {
  it('reads light outside a Provider', () => {
    render(<ModeReader />);
    expect(document.querySelector('output').textContent).toBe('light');
  });

  it.each(THEME_MODES)('reads the Provider value %s', (mode) => {
    render(<ThemeModeContext.Provider value={mode}><ModeReader /></ThemeModeContext.Provider>);
    expect(document.querySelector('output').textContent).toBe(mode);
  });

  it('normalizes a stray Provider value', () => {
    render(<ThemeModeContext.Provider value="blue"><ModeReader /></ThemeModeContext.Provider>);
    expect(document.querySelector('output').textContent).toBe('light');
  });
});

describe('index.html pre-paint theme script', () => {
  it('is an inline classic script in <head>, before the module entry', () => {
    expect(prePaintScript).toBeTruthy();
    expect(html.indexOf('<script>')).toBeLessThan(html.indexOf('<script type="module"'));
    expect(html.indexOf('<script>')).toBeLessThan(html.indexOf('</head>'));
    // Same key and attribute as shell/themeMode.js.
    expect(prePaintScript).toContain('localStorage.getItem(\'oc_theme_mode\')');
    expect(prePaintScript).toContain("JSON.parse(");
    expect(prePaintScript).toContain("'data-theme'");
    expect(prePaintScript).toContain('try {');
    expect(prePaintScript).toContain('} catch');
    expect(prePaintScript).not.toContain('import ');
  });

  it('applies dark before the first paint when the stored mode is dark', () => {
    localStorage.setItem(THEME_MODE_KEY, JSON.stringify('dark'));
    expect(() => new Function(prePaintScript)()).not.toThrow();
    expect(htmlElement().getAttribute('data-theme')).toBe('dark');
    expect(htmlElement().matches(darkSelector)).toBe(true);
    // The controller agrees with the pre-paint decision on mount (no flip).
    expect(render(<ModeProbe />).getByRole('button').textContent).toBe('dark');
    expect(htmlElement().dataset.theme).toBe('dark');
  });

  it.each([
    ['no stored value', null],
    ['a stored light mode', JSON.stringify('light')],
    ['a stored value that is not a mode', JSON.stringify('blue')],
    ['a hand-edited value that is not JSON', 'dark'],
  ])('leaves the default (no attribute) for %s', (_label, raw) => {
    if (raw !== null) localStorage.setItem(THEME_MODE_KEY, raw);
    expect(() => new Function(prePaintScript)()).not.toThrow();
    expect(htmlElement().getAttribute('data-theme')).toBeNull();
    // Light is what the stylesheet's :root paints without the attribute.
    expect(/color-scheme\s*:\s*light;/.test(tokenCss)).toBe(true);
  });

  it('never throws when storage is unavailable', () => {
    const saved = Object.getOwnPropertyDescriptor(window, 'localStorage');
    Object.defineProperty(window, 'localStorage', { get() { throw new Error('blocked'); }, configurable: true });
    try {
      expect(() => new Function(prePaintScript)()).not.toThrow();
      expect(htmlElement().getAttribute('data-theme')).toBeNull();
    } finally {
      Object.defineProperty(window, 'localStorage', saved);
    }
  });
});
