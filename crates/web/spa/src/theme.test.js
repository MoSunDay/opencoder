// Compare actual CSS declarations with antd tokens, one section per theme
// mode, and check source references. The per-mode value contracts (palette
// literals, tints / surfaces values, cross-mode literal bans, back-compat
// exports) live in themeModes.test.js.
import { readdirSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { theme as antdTheme } from 'antd';
import {
  DEFAULT_THEME_MODE, FONT_SIZE, PALETTES, SANS, THEME_MODES, buildTheme, surfacesFor, tintsFor, withAlpha,
} from './theme.js';
import { MONO } from './ui/mono.js';

/// app.css inlines the token / shell / canvas sheets; the --oc-* blocks live
/// in the token sheet, the shell and canvas rules are read where a layout
/// contract (48px header, 16px padding, 6px radius, no shadow) is asserted.
const stylesheet = (name) => readFileSync(new URL(name, import.meta.url), 'utf8');
const appCss = stylesheet('./app.css');
const tokenCss = stylesheet('./styles/tokens.css');
const shellCss = stylesheet('./styles/shell.css');
const canvasCss = stylesheet('./styles/canvas.css');

const stripComments = (s) => s.replace(/\/\*[\s\S]*?\*\//g, '');
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/// Selector of the block that carries a mode's colors: `:root` is the light
/// (default) set, `:root[data-theme="dark"]` overrides it for dark.
const blockSelector = (mode) => (mode === 'dark' ? ':root[data-theme="dark"]' : ':root');

/// Declaration block (comments stripped) of a mode's token block. Comments
/// are stripped first: the blocks carry explanatory comments between
/// declarations, and a value must never absorb one.
const blockOf = (mode) => {
  const m = new RegExp(`${escapeRe(blockSelector(mode))}\\s*\\{([\\s\\S]*?)\\n\\}`).exec(stripComments(tokenCss));
  expect(m, `tokens.css must declare a ${blockSelector(mode)} block`).toBeTruthy();
  return m[1];
};
/// The default-mode block = the FIRST :root block (ui/mono.test.js reads the
/// same one for the fonts, which only :root declares).
const rootBlock = () => blockOf(DEFAULT_THEME_MODE);

/// Declared --oc-* vars of a mode as { name: value }, values whitespace-normalized.
const declaredVars = (mode = DEFAULT_THEME_MODE) => {
  const out = {};
  const re = /(--oc-[\w-]+)\s*:\s*([^;]+);/g;
  for (const m of blockOf(mode).matchAll(re)) {
    out[m[1]] = m[2].replace(/\s+/g, ' ').trim();
  }
  return out;
};

/// Declaration block of one top-level rule, e.g. ruleBlock(shellCss, '.fleet-content').
const ruleBlock = (source, selector) => {
  const re = new RegExp(`(?:^|\\n)${escapeRe(selector)}\\s*\\{([^}]*)\\}`);
  const m = re.exec(stripComments(source));
  expect(m, `${selector} rule must exist`).toBeTruthy();
  return m[1].replace(/\s+/g, ' ');
};

/// Color/shadow comparison ignores all whitespace: antd emits
/// `rgba(0,0,0,0.88)` while Prettier-style CSS writes `rgba(0, 0, 0, 0.88)`.
const squash = (v) => String(v).replace(/\s+/g, '').toLowerCase();

/// CSS-only accents per mode (no antd twin).
const ACCENTS = {
  light: [
    ['--oc-accent-user', '#0f7b8a'],
    ['--oc-accent-ai', '#8250df'],
    ['--oc-accent-binary', '#a475f9'],
    ['--oc-heading', '#1a7f37'],
  ],
  dark: [
    ['--oc-accent-user', '#39c5cf'],
    ['--oc-accent-ai', '#b392f0'],
    ['--oc-accent-binary', '#d2a8ff'],
    ['--oc-heading', '#56d364'],
  ],
};

/// antd design tokens derived from the mode's config, computed once per mode.
/// getDesignToken runs the real seed -> map -> alias pipeline over our
/// config (the mode's algorithm + reference-hue pin), so lockstep assertions
/// compare computed values, not a second hardcoded copy: if someone retunes
/// colorPrimary, colorPrimaryBg follows and the CSS twin is flagged until it
/// is updated too.
const designTokens = {};
const tokensOf = (mode) => (designTokens[mode] ??= antdTheme.getDesignToken(buildTheme(mode)));

describe('token stylesheet structure', () => {
  it('declares the light set on :root and the dark override on :root[data-theme="dark"]', () => {
    expect(rootBlock()).toMatch(/color-scheme\s*:\s*light;/);
    expect(blockOf('dark')).toMatch(/color-scheme\s*:\s*dark;/);
    // Every color of :root is overridden by the dark block, and the override
    // really changes the value (panels cast no shadow in either mode).
    const light = declaredVars('light');
    const dark = declaredVars('dark');
    const isType = (name) => /^--oc-(font-sans|font-size-base|mono)$/.test(name);
    expect(Object.keys(dark).sort()).toEqual(Object.keys(light).filter((name) => !isType(name)).sort());
    for (const [name, value] of Object.entries(dark)) {
      if (name !== '--oc-shadow-panel') expect(value, name).not.toBe(light[name]);
    }
    // Type is mode-independent: declared once, in :root only.
    for (const name of Object.keys(light).filter(isType)) {
      expect(dark[name], `${name} must not repeat in the dark block`).toBeUndefined();
    }
  });

  it('leaves no var(--oc-*) reference dangling in production sources', () => {
    const declared = new Set([...Object.keys(declaredVars('light')), ...Object.keys(declaredVars('dark'))]);
    const srcFiles = readdirSync(new URL('.', import.meta.url), { recursive: true })
      .filter((p) => typeof p === 'string')
      .map((p) => p.split(/[\\/]/).join('/'))
      .filter((p) => /\.(css|js|jsx|ts|tsx)$/.test(p))
      .filter((p) => !/(^|\/)(node_modules|__tests__|test|fixtures)(\/|$)|(?:\.test|testSupport|setup-dom)\./.test(p));
    const usedBy = new Map();
    for (const name of srcFiles) {
      const src = stripComments(readFileSync(new URL(`./${name}`, import.meta.url), 'utf8'));
      for (const m of src.matchAll(/var\(\s*(--oc-[\w-]+)/g)) {
        if (!usedBy.has(m[1])) usedBy.set(m[1], new Set());
        usedBy.get(m[1]).add(name);
      }
    }
    // Prove the walk covers each source type and reads inline JS references.
    for (const extension of ['css', 'js', 'jsx', 'ts', 'tsx']) {
      expect(srcFiles.some((p) => p.endsWith(`.${extension}`)), `scan ${extension}`).toBe(true);
    }
    expect(usedBy.get('--oc-mono')?.has('ui/mono.js')).toBe(true);
    // The split sheets are part of the walk (they reference the tokens).
    expect(usedBy.get('--oc-panel-bg')?.has('styles/shell.css')).toBe(true);
    expect(usedBy.get('--oc-primary-rgb')?.has('styles/canvas.css')).toBe(true);
    // The mode-shared washes: body hue, floating shadow, canvas veil.
    expect(usedBy.get('--oc-text-rgb')?.has('app.css')).toBe(true);
    expect(usedBy.get('--oc-shadow-floating')?.has('chat.jsx')).toBe(true);
    expect(usedBy.get('--oc-veil')?.has('styles/canvas.css')).toBe(true);
    const dangling = [...usedBy.keys()]
      .filter((v) => !declared.has(v))
      .sort()
      .map(
        (v) =>
          `${v} used by ${[...usedBy.get(v)].sort().join(', ')}`,
      );
    expect(dangling, dangling.join('\n')).toEqual([]);
  });
});

describe.each(THEME_MODES)('CSS palette (%s)', (mode) => {
  const declared = () => declaredVars(mode);

  it('declares the mode color-scheme so native controls follow the theme', () => {
    expect(blockOf(mode)).toMatch(new RegExp(`color-scheme\\s*:\\s*${mode};`));
  });

  it.each(ACCENTS[mode])('keeps the CSS-only color %s', (name, value) => {
    expect(declared()[name]).toBe(value);
  });

  it('keeps every --oc-*-rgb twin equal to its hex sibling', () => {
    // rgba(var(--oc-primary-rgb), a) washes and focus rings must mix the
    // exact hue the hex var paints, or a retuned hex silently leaves a
    // drifted twin painting e.g. a cyan-tinted avatar with a blue-green glyph while every
    // other test still passes.
    const vars = declared();
    const rgbVars = Object.keys(vars).filter((k) => k.endsWith('-rgb')).sort();
    expect(rgbVars).toEqual([
      '--oc-accent-ai-rgb',
      '--oc-accent-user-rgb',
      '--oc-error-rgb',
      '--oc-primary-rgb',
      '--oc-success-rgb',
      '--oc-text-rgb',
      '--oc-warning-rgb',
    ]);
    const offenders = [];
    for (const rgb of rgbVars) {
      const hexName = rgb.slice(0, -'-rgb'.length);
      const hex = vars[hexName];
      if (!/^#[0-9a-fA-F]{6}$/.test(hex || '')) {
        offenders.push(`${rgb}: missing #rrggbb twin ${hexName} (got ${hex})`);
        continue;
      }
      const n = parseInt(hex.slice(1), 16);
      const want = `${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}`;
      if (vars[rgb] !== want) {
        offenders.push(`${rgb}: css=${vars[rgb]} want=${want} (from ${hexName}=${hex})`);
      }
    }
    expect(offenders, offenders.join('\n')).toEqual([]);
  });

  it.each([
    ['--oc-primary-bg', '--oc-primary-rgb'],
    ['--oc-success-bg', '--oc-success-rgb'],
    ['--oc-warning-bg', '--oc-warning-rgb'],
    ['--oc-error-bg', '--oc-error-rgb'],
  ])('mixes the %s wash from %s', (wash, rgb) => {
    const vars = declared();
    const m = /^rgba\((\d+), (\d+), (\d+), (0\.\d+)\)$/.exec(vars[wash]);
    expect(m, `${wash} must be an rgba() wash`).toBeTruthy();
    expect(`${m[1]}, ${m[2]}, ${m[3]}`).toBe(vars[rgb]);
    expect(m[4]).toBe('0.15');
  });
});

describe.each(THEME_MODES)('palette lockstep (%s): antd derived tokens <-> CSS twins', (mode) => {
  const declared = () => declaredVars(mode);
  const tokens = () => tokensOf(mode);

  const twins = [
    ['--oc-primary', 'colorPrimary'],
    ['--oc-primary-bg', 'colorPrimaryBg'],
    ['--oc-bg-layout', 'colorBgLayout'],
    ['--oc-panel-bg', 'colorBgContainer'],
    ['--oc-bg-container', 'colorBgElevated'],
    ['--oc-border', 'colorBorderSecondary'],
    ['--oc-border-strong', 'colorBorder'],
    ['--oc-success', 'colorSuccess'],
    ['--oc-success-bg', 'colorSuccessBg'],
    ['--oc-error', 'colorError'],
    ['--oc-error-bg', 'colorErrorBg'],
    ['--oc-warning', 'colorWarning'],
    ['--oc-warning-bg', 'colorWarningBg'],
    ['--oc-text', 'colorText'],
    ['--oc-text-secondary', 'colorTextSecondary'],
    ['--oc-text-tertiary', 'colorTextTertiary'],
    ['--oc-shadow-panel', 'boxShadowTertiary'],
    ['--oc-shadow-floating', 'boxShadow'],
    ['--oc-mask-bg', 'colorBgMask'],
  ];

  it.each(twins)('%s equals antd %s', (cssVar, tokenKey) => {
    expect(squash(declared()[cssVar]), `${cssVar} vs ${tokenKey}`)
      .toBe(squash(tokens()[tokenKey]));
  });

  it('mirrors the row hover as the Table row hover wash', () => {
    expect(squash(declared()['--oc-row-hover'])).toBe(squash(buildTheme(mode).components.Table.rowHoverBg));
    expect(squash(declared()['--oc-row-hover'])).toBe(squash(tintsFor(mode).rowHover));
  });

  it('pins --oc-fill-subtle to the component tokens that consume it', () => {
    // Not colorFillAlter: that alias is a transparent overlay. The opaque
    // twin belongs to the Table head, the Descriptions label column, the Tag
    // fill and the Segmented track, which are the surfaces raw CSS mimics.
    const { Table, Descriptions, Tag, Segmented } = buildTheme(mode).components;
    expect(squash(declared()['--oc-fill-subtle'])).toBe(squash(Table.headerBg));
    expect(squash(declared()['--oc-fill-subtle'])).toBe(squash(Descriptions.labelBg));
    expect(squash(declared()['--oc-fill-subtle'])).toBe(squash(Tag.defaultBg));
    expect(squash(declared()['--oc-fill-subtle'])).toBe(squash(Segmented.trackBg));
  });

  it('keeps --oc-text-tertiary an opaque hex (antd derives rgba by default)', () => {
    // Pinned as an alias override so the raw-CSS DAG canvas and the antd
    // description text share one flat color.
    expect(declared()['--oc-text-tertiary']).toMatch(/^#[0-9a-f]{6}$/);
    expect(declared()['--oc-text-tertiary']).toBe(PALETTES[mode].textTertiary);
  });

  it('derives the washes from the palette hex, not from a second copy', () => {
    const palette = PALETTES[mode];
    const tints = tintsFor(mode);
    expect(withAlpha('#58a6ff', 0.15)).toBe('rgba(88, 166, 255, 0.15)');
    expect(tints.primary).toBe(withAlpha(palette.primary, 0.15));
    expect(tints.primaryHover).toBe(withAlpha(palette.primary, 0.25));
    expect(tints.success).toBe(withAlpha(palette.success, 0.15));
    expect(tints.warning).toBe(withAlpha(palette.warning, 0.15));
    expect(tints.error).toBe(withAlpha(palette.error, 0.15));
    expect(tints.focus).toBe(withAlpha(palette.primary, 0.4));
  });
});

describe.each(THEME_MODES)('theme config shape (%s)', (mode) => {
  const theme = () => buildTheme(mode);
  const tokens = () => tokensOf(mode);
  const palette = PALETTES[mode];
  const tints = tintsFor(mode);
  const surfaces = surfacesFor(mode);

  it('runs the mode algorithm and pins the reference hues after it', () => {
    expect(theme().algorithm).toHaveLength(2);
    expect(theme().algorithm[0]).toBe(mode === 'dark' ? antdTheme.darkAlgorithm : antdTheme.defaultAlgorithm);
    // The dark palette alone returns #4e90dc for the #58a6ff seed (the light
    // one shifts it the same way); the pin restores the contract hue while
    // the palette keeps hover / active.
    const hues = {
      colorPrimary: palette.primary,
      colorInfo: palette.primary,
      colorLink: palette.primary,
      colorSuccess: palette.success,
      colorWarning: palette.warning,
      colorError: palette.error,
    };
    for (const [key, value] of Object.entries(hues)) {
      expect(tokens()[key], key).toBe(value);
    }
    expect(tokens().colorLinkHover).toBe(tokens().colorPrimaryHover);
    expect(tokens().colorLinkActive).toBe(tokens().colorPrimaryActive);
    expect(tokens().colorPrimaryHover).not.toBe(palette.primary);
    expect(tokens().colorPrimaryActive).not.toBe(palette.primary);
    // Surfaces and text prove the mode map, not just the seeds.
    expect(tokens().colorBgContainer).toBe(palette.panel);
    expect(tokens().colorText).toBe(palette.text);
    expect(tokens().colorBgMask).toBe(surfaces.maskBg);
  });

  it('routes every palette color through the palette object', () => {
    const { token, components } = theme();
    expect(token.colorPrimary).toBe(palette.primary);
    expect(token.colorBgLayout).toBe(palette.bgLayout);
    expect(token.colorBorderSecondary).toBe(palette.border);
    expect(token.colorBorder).toBe(palette.borderStrong);
    expect(token.boxShadowTertiary).toBe(surfaces.shadowPanel);
    expect(token.boxShadow).toBe(surfaces.shadowFloating);
    expect(token.boxShadowSecondary).toBe(surfaces.shadowFloating);
    expect(token.dropShadowPopover).toBe(surfaces.dropShadowPopover);
    expect(token.colorBgMask).toBe(surfaces.maskBg);
    expect(components.Table.headerBg).toBe(palette.fillSubtle);
    expect(components.Table.borderColor).toBe(palette.border);
    expect(components.Descriptions.labelBg).toBe(palette.fillSubtle);
    expect(components.Card.colorBorderSecondary).toBe(palette.border);
    expect(components.Layout.bodyBg).toBe(palette.bgLayout);
    expect(components.Layout.siderBg).toBe(palette.panel);
    expect(components.Layout.lightSiderBg).toBe(palette.panel);
    expect(components.Layout.headerBg).toBe(palette.panel);
    expect(components.Segmented.itemSelectedBg).toBe(palette.panel);
    expect(components.Tag.defaultBg).toBe(palette.fillSubtle);
  });

  it('pins --oc-border-strong to the control border tokens', () => {
    // The global colorBorder carries it too (inputs, selects, default
    // buttons all read the same value), so the CSS var has one source.
    const { components } = theme();
    expect(tokens().colorBorder).toBe(palette.borderStrong);
    expect(components.Button.defaultBorderColor).toBe(palette.borderStrong);
    expect(components.Input.colorBorder).toBe(palette.borderStrong);
    expect(components.Select.colorBorder).toBe(palette.borderStrong);
    expect(declaredVars(mode)['--oc-border-strong']).toBe(palette.borderStrong);
  });

  it('keeps the radius scale: Tag 4 < primary 6 (controls, cards, sheet, nodes) < floating LG 8', () => {
    // borderRadius is a SEED: genRadius(6) derives SM=4 and LG=8; the LG
    // only reaches floating layers (popover / dropdown boxes), Card is
    // pinned back to the primary 6 like the sheet and the DAG canvases.
    const { token, components } = theme();
    expect(token.borderRadius).toBe(6);
    expect(tokens().borderRadiusLG).toBe(8);
    expect(tokens().borderRadiusSM).toBe(4);
    expect(components.Card.borderRadiusLG).toBe(6);
    expect(components.Tag.borderRadiusSM).toBe(4);
    expect(components.Menu.itemBorderRadius).toBe(6);
    for (const [sheet, selector] of [
      [shellCss, '.fleet-sheet'],
      [shellCss, '.fleet-brand'],
      [canvasCss, '.dag-detail-graph'],
      [canvasCss, '.dag-edit-stage'],
      [canvasCss, '.dag-edit-node'],
      [canvasCss, '.dag-node'],
    ]) {
      expect(ruleBlock(sheet, selector), selector).toContain('border-radius: 6px;');
    }
  });

  it('sizes the header at 48px and the content gap / padding at 16px', () => {
    const { Layout } = theme().components;
    expect(Layout.headerHeight).toBe(48);
    expect(Layout.headerPadding).toBe('0 16px');
    expect(ruleBlock(shellCss, '.fleet-content')).toContain('padding: 16px;');
    expect(ruleBlock(shellCss, '.fleet-header')).toContain('gap: 16px;');
    expect(ruleBlock(shellCss, '.oc-page-header')).toContain('margin-bottom: 16px;');
    // Header / sheet separate by their border alone: no soft shadow.
    expect(ruleBlock(shellCss, '.fleet-header')).toContain('border-bottom: 1px solid var(--oc-border);');
    expect(ruleBlock(shellCss, '.fleet-header')).not.toContain('box-shadow');
    expect(ruleBlock(shellCss, '.fleet-sheet')).toContain('border: 1px solid var(--oc-border);');
    expect(ruleBlock(shellCss, '.fleet-sheet')).toContain('box-shadow: var(--oc-shadow-panel);');
    expect(declaredVars(mode)['--oc-shadow-panel']).toBe('none');
  });

  it('floats modal / popup / popover layers on one drop, panels cast none', () => {
    // antd's defaults for these are white-based washes (rgba(255,255,255,
    // 0.01-0.12)) that vanish on the canvas, and the popover one is a glow:
    // every floating shadow mirrors shadowFloating, panel shadows are none.
    expect(tokens().boxShadow).toBe(surfaces.shadowFloating); // Modal / Notification container
    expect(tokens().boxShadowSecondary).toBe(surfaces.shadowFloating); // dropdown / select / picker popups
    expect(tokens().dropShadowPopover).toBe(`drop-shadow(${surfaces.shadowFloating})`); // Popover / Tooltip root
    expect(tokens().boxShadowTertiary).toBe('none'); // borderless Card
    for (const key of ['boxShadow', 'boxShadowSecondary', 'dropShadowPopover']) {
      expect(squash(tokens()[key]), key).not.toContain('255,255,255');
    }
    // The raw-CSS floating surfaces read the same values through the twins
    // (their rules are pinned in themeModes.test.js with the literal bans).
    expect(declaredVars(mode)['--oc-shadow-floating']).toBe(surfaces.shadowFloating);
    expect(declaredVars(mode)['--oc-mask-bg']).toBe(surfaces.maskBg);
  });

  it('borders the antd 6 panel classes, never the antd 5 element names', () => {
    // antd 6 renamed the inner elements: the Modal panel is
    // .ant-modal-container, the popover panel .ant-popover-container, the
    // drawer panel .ant-drawer-content-wrapper > -section, the collapse
    // body .ant-collapse-body. A rule on the antd 5 names (-content /
    // -inner / -content-box) matches nothing and silently does nothing.
    const sheets = { appCss, shellCss, canvasCss };
    const legacy = [
      /\.ant-modal-content(?![-\w])/,
      /\.ant-popover-inner(?![-\w])/,
      /\.ant-drawer-content(?![-\w])/,
      /\.ant-collapse-content(?![-\w])/,
    ];
    for (const [name, source] of Object.entries(sheets)) {
      for (const re of legacy) {
        expect(re.test(stripComments(source)), `${name}: ${re.source}`).toBe(false);
      }
    }
    // Modal container / dropdown menu / select + picker popups: antd ships
    // them borderless, so app.css restates the hairline (one grouped rule).
    const grouped = /\.ant-modal \.ant-modal-container,[\s\S]*?\{([^}]*)\}/.exec(stripComments(appCss));
    expect(grouped, 'floating-layer border rule').toBeTruthy();
    for (const selector of [
      '.ant-modal .ant-modal-container',
      '.ant-dropdown .ant-dropdown-menu',
      '.ant-select-dropdown',
      '.ant-picker-panel-container',
    ]) {
      expect(grouped[0]).toContain(selector);
    }
    expect(grouped[1]).toContain('border: 1px solid var(--oc-border);');
    expect(grouped[1]).not.toContain('box-shadow: none');
    // Popover / Tooltip rely on the drop-shadow filter (the clip-path arrow
    // cannot carry a border); only the arrowless brand popover gets a
    // hairline, in the shell sheet, on the antd 6 container class.
    const brand = ruleBlock(shellCss, '.fleet-brand-popover .ant-popover-container');
    expect(brand).toContain('border: 1px solid var(--oc-border);');
    expect(brand).toContain('padding: 6px;');
    // Docked drawers: hairline on the inner edge only, border-box so a
    // 100vw drawer cannot overflow by it; header / body keep the 16px gap.
    for (const side of ['right', 'left']) {
      const edge = side === 'right' ? 'border-left' : 'border-right';
      const wrapper = ruleBlock(appCss, `.ant-drawer-${side} > .ant-drawer-content-wrapper`);
      expect(wrapper).toContain(`${edge}: 1px solid var(--oc-border);`);
      expect(wrapper).toContain('box-sizing: border-box;');
    }
    expect(ruleBlock(appCss, '.ant-drawer .ant-drawer-body')).toContain('padding: 16px;');
    expect(ruleBlock(appCss, '.ant-collapse-body pre')).toContain('white-space: pre-wrap;');
  });

  it('selects the Menu pill instead of the right-hand active bar', () => {
    const { Menu } = theme().components;
    expect(Menu.activeBarBorderWidth).toBe(0);
    expect(Menu.itemBg).toBe('transparent');
    expect(Menu.itemSelectedBg).toBe(tints.primary);
    expect(Menu.itemSelectedColor).toBe(palette.primary);
    expect(Menu.itemHoverBg).toBe(palette.fillSubtle);
    expect(Menu.itemHoverColor).toBe(palette.text);
    expect(Menu.itemColor).toBe(palette.textSecondary);
  });

  it('drops the Table header split line and keeps rows light', () => {
    const { Table } = theme().components;
    expect(Table.headerSplitColor).toBe('transparent');
    expect(Table.headerColor).toBe(palette.textSecondary);
    expect(Table.rowHoverBg).toBe(tints.rowHover);
    expect(Table.rowSelectedBg).toBe(tints.primary);
    expect(Table.rowSelectedHoverBg).toBe(tints.primaryHover);
    expect(Table.cellPaddingBlock).toBe(10);
    expect(Table.cellPaddingInline).toBe(12);
  });

  it('leaves no other-mode selected / hover / track token in the component config', () => {
    // Every selected / hover / track surface is a palette fill or a tint of
    // the reference hue; buttons cast no shadow at all. (The literal lists
    // are enforced on the whole config in themeModes.test.js.)
    const { Segmented, Tag, Button, Tabs, Menu } = theme().components;
    expect(Segmented.trackBg).toBe(palette.fillSubtle);
    expect(Segmented.itemSelectedColor).toBe(palette.text);
    expect(Tag.defaultColor).toBe(palette.textSecondary);
    expect(Button.primaryShadow).toBe('none');
    expect(Button.defaultShadow).toBe('none');
    expect(Button.dangerShadow).toBe('none');
    expect(Tabs.itemColor).toBe(palette.textSecondary);
    expect(Tabs.itemSelectedColor).toBe(palette.primary);
    expect(Menu.itemSelectedBg).toMatch(/^rgba\(/);
    expect(Menu.itemSelectedBg).toBe(tints.primary);
  });

  it('pins the antd code face to the same stack as --oc-mono', () => {
    // <Typography.Text code> reads token.fontFamilyCode; if it forks from
    // MONO / --oc-mono, inline code renders in a different face than every
    // MONO_VAR identifier (antd's own default carries Courier, no
    // ui-monospace).
    expect(theme().token.fontFamilyCode).toBe(MONO);
    expect(theme().token.fontFamilyCode.replace(/\s+/g, ' ').trim()).toBe(declaredVars()['--oc-mono']);
  });

  it('pins the prose face and the base size to the stylesheet', () => {
    expect(theme().token.fontFamily).toBe(SANS);
    expect(squash(theme().token.fontFamily)).toBe(squash(declaredVars()['--oc-font-sans']));
    for (const face of ['-apple-system', 'Segoe UI', 'PingFang SC', 'Microsoft YaHei', 'sans-serif']) {
      expect(SANS).toContain(face);
    }
    expect(theme().token.fontSize).toBe(FONT_SIZE);
    expect(theme().token.fontSize).toBe(13);
    expect(theme().token.fontSizeSM).toBe(12);
    expect(declaredVars()['--oc-font-size-base']).toBe('13px');
    expect(ruleBlock(appCss, 'body')).toContain('font-size: var(--oc-font-size-base);');
    expect(ruleBlock(appCss, 'body')).toContain('font-family: var(--oc-font-sans);');
  });
});
