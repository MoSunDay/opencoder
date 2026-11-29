// @vitest-environment jsdom
// Header theme switch: an icon-only antd text button named after the mode a
// click moves to, pressed while dark, reporting the next mode to the owner.
import '../test/setup-dom.js';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ThemeToggle, themeToggleLabel } from './themeToggle.jsx';

describe('ThemeToggle', () => {
  it.each([
    ['light', '切换到深色主题', 'false', 'dark'],
    ['dark', '切换到浅色主题', 'true', 'light'],
  ])('in %s mode is named %s, aria-pressed %s and reports %s on click', (mode, label, pressed, next) => {
    const onChange = vi.fn();
    render(<ThemeToggle mode={mode} onChange={onChange} />);
    const button = screen.getByRole('button', { name: label });
    expect(button.getAttribute('aria-label')).toBe(label);
    expect(button.getAttribute('aria-pressed')).toBe(pressed);
    expect(button.querySelector('.anticon')).toBeTruthy(); // the mode icon
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.click(button);
    expect(onChange).toHaveBeenCalledOnce();
    expect(onChange).toHaveBeenCalledWith(next);
    expect(screen.queryByRole('button', { name: next === 'dark' ? '切换到浅色主题' : '切换到深色主题' })).toBeNull();
  });

  it('swaps the icon with the mode: moon in light, sun in dark', () => {
    const view = render(<ThemeToggle mode="light" onChange={vi.fn()} />);
    const lightIcon = view.container.querySelector('.anticon').getAttribute('aria-label');
    view.rerender(<ThemeToggle mode="dark" onChange={vi.fn()} />);
    const darkIcon = view.container.querySelector('.anticon').getAttribute('aria-label');
    expect(lightIcon).toBe('moon');
    expect(darkIcon).toBe('sun');
  });

  it('is a small text button that fits the header side block without a text label', () => {
    render(<ThemeToggle mode="light" onChange={vi.fn()} />);
    const button = screen.getByRole('button', { name: '切换到深色主题' });
    expect(button.classList.contains('ant-btn-text')).toBe(true);
    expect(button.classList.contains('ant-btn-sm')).toBe(true);
    expect(button.classList.contains('fleet-theme-toggle')).toBe(true);
    expect(button.textContent.trim()).toBe(''); // icon only: the name is aria-label
    expect(button.getAttribute('type')).toBe('button');
  });

  it('treats an unknown mode as light', () => {
    render(<ThemeToggle mode="blue" onChange={vi.fn()} />);
    const button = screen.getByRole('button', { name: '切换到深色主题' });
    expect(button.getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(button);
  });

  it('names the target mode', () => {
    expect(themeToggleLabel('light')).toBe('切换到深色主题');
    expect(themeToggleLabel('dark')).toBe('切换到浅色主题');
    expect(themeToggleLabel(undefined)).toBe('切换到深色主题');
  });
});
