// Per-mode value contracts of the theme: the palette / tints / surfaces
// literals of each mode, the default-mode back-compat exports, and the
// cross-mode literal bans (no dark value in the light set, no light value in
// the dark set, no mode value at all in a sheet shared by both modes).
// theme.test.js carries the antd <-> CSS lockstep per mode.
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { theme as antdTheme } from 'antd';
import {
  DEFAULT_THEME_MODE, PALETTES, THEME_MODES, algorithm, buildTheme, dropShadowPopover, maskBg, palette,
  shadowFloating, shadowPanel, surfacesFor, theme, tints, tintsFor,
} from './theme.js';

const stylesheet = (name) => readFileSync(new URL(name, import.meta.url), 'utf8');
const tokenCss = stylesheet('./styles/tokens.css');
const stripComments = (s) => s.replace(/\/\*[\s\S]*?\*\//g, '');
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/// Declaration block of one top-level rule, whitespace-normalized.
const ruleBlock = (source, selector) => {
  const re = new RegExp(`(?:^|\\n)${escapeRe(selector)}\\s*\\{([^}]*)\\}`);
  const m = re.exec(stripComments(source));
  expect(m, `${selector} rule must exist`).toBeTruthy();
  return m[1].replace(/\s+/g, ' ');
};

/// `:root` carries the light set, `:root[data-theme="dark"]` the dark one.
const blockSelector = (mode) => (mode === 'dark' ? ':root[data-theme="dark"]' : ':root');
const blockOf = (mode) => {
  const m = new RegExp(`${escapeRe(blockSelector(mode))}\\s*\\{([\\s\\S]*?)\\n\\}`).exec(stripComments(tokenCss));
  expect(m, `tokens.css must declare a ${blockSelector(mode)} block`).toBeTruthy();
  return m[1];
};
const declaredVars = (mode) => {
  const out = {};
  for (const m of blockOf(mode).matchAll(/(--oc-[\w-]+)\s*:\s*([^;]+);/g)) out[m[1]] = m[2].replace(/\s+/g, ' ').trim();
  return out;
};

/// The contract values, spelled out once per mode (theme.js derives them the
/// same way; a retune must touch both sides on purpose).
const PALETTE_VALUES = {
  light: {
    primary: '#0969da', bgLayout: '#f6f8fa', panel: '#ffffff', fillSubtle: '#f6f8fa', border: '#d0d7de',
    borderStrong: '#afb8c1', text: '#1f2328', textSecondary: '#656d76', textTertiary: '#8c959f',
    success: '#1a7f37', warning: '#9a6700', error: '#cf222e',
  },
  dark: {
    primary: '#58a6ff', bgLayout: '#0d1117', panel: '#161b22', fillSubtle: '#21262d', border: '#30363d',
    borderStrong: '#484f58', text: '#e6edf3', textSecondary: '#8b949e', textTertiary: '#6e7681',
    success: '#3fb950', warning: '#d29922', error: '#f85149',
  },
};
/// palette key -> the --oc-* variable that paints it (same kebab-case name).
const CSS_VAR = {
  primary: '--oc-primary', bgLayout: '--oc-bg-layout', panel: '--oc-panel-bg', fillSubtle: '--oc-fill-subtle',
  border: '--oc-border', borderStrong: '--oc-border-strong', text: '--oc-text', textSecondary: '--oc-text-secondary',
  textTertiary: '--oc-text-tertiary', success: '--oc-success', warning: '--oc-warning', error: '--oc-error',
};
const SURFACES = {
  light: {
    shadowPanel: 'none',
    shadowFloating: '0 8px 24px rgba(31, 35, 40, 0.16)',
    dropShadowPopover: 'drop-shadow(0 8px 24px rgba(31, 35, 40, 0.16))',
    maskBg: 'rgba(31, 35, 40, 0.45)',
  },
  dark: {
    shadowPanel: 'none',
    shadowFloating: '0 8px 24px rgba(1, 4, 9, 0.5)',
    dropShadowPopover: 'drop-shadow(0 8px 24px rgba(1, 4, 9, 0.5))',
    maskBg: 'rgba(1, 4, 9, 0.75)',
  },
};
/// Table row hover: the mode's body text hue at 4%.
const ROW_HOVER = { light: 'rgba(31, 35, 40, 0.04)', dark: 'rgba(230, 237, 243, 0.04)' };

/// Every literal the light conversion left behind, in one list. A single
/// occurrence in the dark set means a token slipped back.
const LIGHT_ERA = [
  '#1677ff', '22, 119, 255', '#f4f6f8', '#eef1f5', '#d3dae2', '#fafbfc', '#e8f1ff', '#f5f9ff', '#f0f2f5',
  '#ffffff', '#fff', '#8c8c8c', '#52c41a', '#f6ffed', '#ff4d4f', '#fff2f0', '#faad14', '#13c2c2', '#9254de',
  '#722ed1', '#389e0d', 'rgba(0, 0, 0,', 'rgba(16, 24, 40', 'rgba(22, 119, 255',
];
/// The light palette hues: a hit in the dark set means a light value leaked in.
const LIGHT_HUES = [
  '#0969da', '#f6f8fa', '#d0d7de', '#afb8c1', '#1f2328', '#656d76', '#8c959f', '#1a7f37', '#9a6700', '#cf222e',
  'rgba(31, 35, 40,',
];
/// The dark palette hues + the dark rgba() bases: a hit in the light set
/// means a dark value leaked in.
const DARK_ERA = [
  '#0d1117', '#161b22', '#21262d', '#30363d', '#484f58', '#e6edf3', '#8b949e', '#6e7681',
  'rgba(230, 237, 243,', 'rgba(1, 4, 9,',
];
/// Per mode, the literals of the OTHER mode.
const OTHER_MODE_LITERALS = { light: DARK_ERA, dark: [...LIGHT_ERA, ...LIGHT_HUES] };
/// Sheets and sources every mode paints with: neither family may appear.
const SHARED_SHEETS = ['app.css', 'styles/shell.css', 'styles/canvas.css', 'project/board/card.css', 'ui/files/files.css'];
const SHARED_SOURCES = ['chat.jsx', 'ui/files/editor.jsx'];

/// `{ name: source }` -> offenders; a hex must end at a non-hex char so
/// #fff does not flag #fff2f0 twice, rgba() literals match verbatim.
const literalOffenders = (sources, literals) => {
  const offenders = [];
  for (const [name, src] of Object.entries(sources)) {
    const lower = src.toLowerCase();
    for (const literal of literals) {
      const pattern = literal.startsWith('#') ? `${literal}(?![0-9a-f])` : literal.replace(/[()]/g, '\\$&');
      if (new RegExp(pattern).test(lower)) offenders.push(`${name}: ${literal}`);
    }
  }
  return offenders;
};

describe('mode registry and default-mode exports', () => {
  it('switches between light and dark, light first', () => {
    expect(THEME_MODES).toEqual(['light', 'dark']);
    expect(DEFAULT_THEME_MODE).toBe('light');
    expect(THEME_MODES).toContain(DEFAULT_THEME_MODE);
    expect(Object.keys(PALETTES)).toEqual(THEME_MODES);
  });

  it('keeps the module-level exports pointing at the default mode', () => {
    // Importers that predate the switch (test/appShell.jsx, ui/mono.test.js)
    // keep receiving one config; it must be exactly buildTheme(default).
    expect(palette).toBe(PALETTES[DEFAULT_THEME_MODE]);
    expect(tints).toEqual(tintsFor(DEFAULT_THEME_MODE));
    expect(theme).toEqual(buildTheme(DEFAULT_THEME_MODE));
    expect(algorithm).toEqual(buildTheme(DEFAULT_THEME_MODE).algorithm);
    expect(algorithm[0]).toBe(antdTheme.defaultAlgorithm);
    expect({ shadowPanel, shadowFloating, dropShadowPopover, maskBg }).toEqual(surfacesFor(DEFAULT_THEME_MODE));
  });
});

describe.each(THEME_MODES)('%s palette', (mode) => {
  it('carries the contract values under the twelve palette keys', () => {
    expect(PALETTES[mode]).toEqual(PALETTE_VALUES[mode]);
    expect(Object.keys(PALETTES[mode])).toEqual(Object.keys(CSS_VAR));
  });

  it('paints the same values through the mode token block', () => {
    const declared = declaredVars(mode);
    for (const [key, name] of Object.entries(CSS_VAR)) {
      expect(declared[name], `${mode} ${name}`).toBe(PALETTE_VALUES[mode][key]);
    }
  });

  it('shares no value with the other mode (every role is retuned)', () => {
    const other = mode === 'dark' ? 'light' : 'dark';
    for (const key of Object.keys(PALETTES[mode])) {
      expect(PALETTES[mode][key], key).not.toBe(PALETTES[other][key]);
    }
  });
});

describe.each(THEME_MODES)('%s tints and surfaces', (mode) => {
  it('hovers rows with the body text hue at 4%', () => {
    expect(tintsFor(mode).rowHover).toBe(ROW_HOVER[mode]);
    expect(tintsFor(mode).focus).toBe(tintsFor(mode).primaryBorder);
  });

  it('floats layers on the mode drop and masks with the mode hue', () => {
    expect(surfacesFor(mode)).toEqual(SURFACES[mode]);
    const declared = declaredVars(mode);
    expect(declared['--oc-shadow-panel']).toBe(SURFACES[mode].shadowPanel);
    expect(declared['--oc-shadow-floating']).toBe(SURFACES[mode].shadowFloating);
    expect(declared['--oc-mask-bg']).toBe(SURFACES[mode].maskBg);
  });

  it('runs the mode algorithm behind the reference-hue pin', () => {
    const built = buildTheme(mode);
    expect(built.algorithm).toHaveLength(2);
    expect(built.algorithm[0]).toBe(mode === 'dark' ? antdTheme.darkAlgorithm : antdTheme.defaultAlgorithm);
  });
});

describe('cross-mode literal bans', () => {
  it.each(THEME_MODES)('keeps the %s token block free of the other mode\'s literals', (mode) => {
    const offenders = literalOffenders({ [`${mode} block`]: blockOf(mode) }, OTHER_MODE_LITERALS[mode]);
    expect(offenders, offenders.join('\n')).toEqual([]);
  });

  it('keeps every mode-specific value out of the sheets and sources both modes share', () => {
    // A literal here would paint one mode's hue in the other mode; the
    // shared rules must read the --oc-* tokens instead.
    const sources = Object.fromEntries([
      ...SHARED_SHEETS.map((name) => [name, stripComments(stylesheet(`./${name}`))]),
      ...SHARED_SOURCES.map((name) => [name, stripComments(stylesheet(`./${name}`))]),
    ]);
    const offenders = literalOffenders(sources, [...LIGHT_ERA, ...LIGHT_HUES, ...DARK_ERA]);
    expect(offenders, offenders.join('\n')).toEqual([]);
  });

  it.each(THEME_MODES)('keeps the %s config free of the other mode\'s literals', (mode) => {
    const sources = {
      [`${mode} theme.js`]: JSON.stringify({
        palette: PALETTES[mode],
        tints: tintsFor(mode),
        surfaces: surfacesFor(mode),
        theme: buildTheme(mode),
      }),
    };
    const offenders = literalOffenders(sources, OTHER_MODE_LITERALS[mode]);
    expect(offenders, offenders.join('\n')).toEqual([]);
  });

  it('routes the former mode-specific literals through the shared tokens', () => {
    const appCss = stylesheet('./app.css');
    const shellCss = stylesheet('./styles/shell.css');
    const canvasCss = stylesheet('./styles/canvas.css');
    // Scrollbar thumbs: body hue at 20% / 40% on hover.
    expect(ruleBlock(appCss, '*')).toContain('scrollbar-color: rgba(var(--oc-text-rgb), 0.2) transparent;');
    expect(ruleBlock(appCss, '::-webkit-scrollbar-thumb')).toContain('background: rgba(var(--oc-text-rgb), 0.2);');
    expect(ruleBlock(appCss, '::-webkit-scrollbar-thumb:hover')).toContain('background: rgba(var(--oc-text-rgb), 0.4);');
    // Category tab hover and the editor active line / gutter: body-hue washes.
    expect(ruleBlock(shellCss, '.fleet-category-tab:hover')).toContain('background: rgba(var(--oc-text-rgb), 0.06);');
    expect(ruleBlock(canvasCss, '.file-editor .cm-editor .cm-activeLine')).toContain('background: rgba(var(--oc-text-rgb), 0.04);');
    expect(ruleBlock(canvasCss, '.file-editor .cm-editor .cm-activeLineGutter')).toContain('background: rgba(var(--oc-text-rgb), 0.06);');
    // React Flow minimap / attribution veils, the task card and the chat
    // menu: the canvas veil / shadow tokens.
    expect(ruleBlock(canvasCss, ':root .react-flow')).toContain('--xy-minimap-mask-background-color-default: var(--oc-veil);');
    expect(ruleBlock(canvasCss, ':root .react-flow')).toContain('--xy-attribution-background-color-default: var(--oc-veil);');
    expect(ruleBlock(stylesheet('./project/board/card.css'), '.project-task-card.ant-card')).toContain('box-shadow: var(--oc-shadow-panel);');
    expect(stripComments(stylesheet('./chat.jsx'))).toContain("boxShadow: 'var(--oc-shadow-floating)'");
    expect(stripComments(stylesheet('./ui/files/editor.jsx'))).toContain("color:'var(--oc-text-secondary)'");
  });
});

/// WCAG 2.x relative luminance of a `#rrggbb` hex.
const luminance = (hex) => {
  const n = parseInt(hex.slice(1), 16);
  const channel = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * channel[0] + 0.7152 * channel[1] + 0.0722 * channel[2];
};

/// WCAG contrast ratio (>= 1) of two opaque hex colors.
const contrast = (a, b) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};

/// Text hues painted over each surface of their mode, with the floor they
/// must clear. Body / secondary / link / status copy is readable text (AA,
/// status tags included); tertiary is placeholder-grade (WCAG exempts
/// inactive text, so only a faint floor); the CSS-only accents and the
/// markdown heading color icon / label roles (3:1 non-text floor).
const TEXT_SURFACES = ['panel', 'bgLayout', 'fillSubtle'];
const CONTRAST_FLOORS = {
  palette: { text: 12, textSecondary: 4.5, textTertiary: 2.5, primary: 4.5, success: 4.5, warning: 4.5, error: 4.5 },
  cssOnly: { '--oc-accent-user': 3, '--oc-accent-ai': 3, '--oc-accent-binary': 3, '--oc-heading': 3 },
};

describe.each(THEME_MODES)('%s contrast lock', (mode) => {
  it('keeps every text hue above its floor on every surface of the mode', () => {
    const declared = declaredVars(mode);
    const pairs = [
      ...Object.entries(CONTRAST_FLOORS.palette).map(([key, floor]) => [key, PALETTES[mode][key], floor]),
      ...Object.entries(CONTRAST_FLOORS.cssOnly).map(([name, floor]) => [name, declared[name], floor]),
    ];
    for (const [name, hue, floor] of pairs) {
      expect(hue, `${mode} ${name}`).toMatch(/^#[0-9a-f]{6}$/);
      for (const surface of TEXT_SURFACES) {
        const ratio = contrast(hue, PALETTES[mode][surface]);
        expect(ratio, `${mode} ${name} on ${surface}: ${ratio.toFixed(2)}`).toBeGreaterThanOrEqual(floor);
      }
    }
  });
});
