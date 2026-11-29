// Theme mode (light / dark) state for the shell: the persisted key, the
// normalizer, the <html data-theme> writer and the context + controller hook
// the components read. index.html repeats the storage read inline so the
// attribute exists before the first paint; this module owns it afterwards.
// The antd ThemeConfig of a mode is built by theme.js buildTheme(mode); the
// --oc-* stylesheet switches on the data-theme attribute alone.
import { createContext, useCallback, useContext, useLayoutEffect, useMemo } from 'react';
import { useLocalStorage } from 'usehooks-ts';
import { DEFAULT_THEME_MODE } from '../theme.js';

/// localStorage key; the value is JSON-serialized by useLocalStorage like
/// the other `oc_*` keys ("dark" / "light").
export const THEME_MODE_KEY = 'oc_theme_mode';

/// Only the exact 'dark' string selects dark; anything else (missing, null,
/// legacy or malformed values) is light.
export const normalizeThemeMode = (value) => (value === 'dark' ? 'dark' : 'light');

/// Writes the mode to <html data-theme="..."> (the selector tokens.css keys
/// its dark block on). A no-op without a DOM so pure-node code may call it.
export const applyThemeMode = (mode) => {
  if (typeof document === 'undefined' || !document.documentElement) return;
  document.documentElement.dataset.theme = normalizeThemeMode(mode);
};

/// The active mode for readers that do not own the switch (themeToggle,
/// entity text preview). Defaults to the app default outside a Provider.
export const ThemeModeContext = createContext(DEFAULT_THEME_MODE);

/// `[mode, setMode]` backed by localStorage. The attribute is applied in a
/// layout effect so it lands before the browser paints the mode change.
/// setMode accepts a mode or an updater and always stores a normalized value.
export const useThemeModeController = () => {
  const [stored, setStored] = useLocalStorage(THEME_MODE_KEY, DEFAULT_THEME_MODE);
  const mode = normalizeThemeMode(stored);
  useLayoutEffect(() => {
    applyThemeMode(mode);
  }, [mode]);
  const setMode = useCallback(
    (next) => setStored(normalizeThemeMode(typeof next === 'function' ? next(mode) : next)),
    [mode, setStored],
  );
  return useMemo(() => [mode, setMode], [mode, setMode]);
};

/// The active mode from the context (normalized, so a stray Provider value
/// can never leak an unknown mode into a reader).
export const useThemeMode = () => normalizeThemeMode(useContext(ThemeModeContext));
