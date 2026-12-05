import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { AppearanceProvider, useTheme } from '../src/appearance';
import { ThemeToggle } from '../src/tong/components/theme-toggle';
import { reconcileLayoutItems, NavigationProvider } from '../src/tong/contexts/NavigationContext';
import { MainLayout } from '../src/tong/components/layout/main-layout';

let queries: Map<string, { matches: boolean; media: string; listeners: Set<() => void>; addEventListener: (event: string, listener: () => void) => void; removeEventListener: (event: string, listener: () => void) => void }>;
function media(query: string, matches: boolean) { window.matchMedia(query); const entry = queries.get(query)!; entry.matches = matches; act(() => entry.listeners.forEach(listener => listener())); }
beforeEach(() => {
  localStorage.clear(); document.documentElement.className = ''; document.documentElement.dataset.theme = '';
  if (!document.querySelector('meta[name="color-scheme"]')) { const meta = document.createElement('meta'); meta.name = 'color-scheme'; document.head.append(meta); }
  queries = new Map();
  vi.stubGlobal('matchMedia', (query: string) => {
    if (!queries.has(query)) {
      const listeners = new Set<() => void>();
      queries.set(query, { matches: query.includes('min-width') || query.includes('pointer'), media: query, listeners, addEventListener: (_event, listener) => { listeners.add(listener); }, removeEventListener: (_event, listener) => { listeners.delete(listener); } });
    }
    return queries.get(query);
  });
});
function Pin() { const { appearance, setAppearance } = useTheme(); return <button onClick={() => setAppearance({ sidebarPinned: !appearance.sidebarPinned })}>{appearance.sidebarPinned ? '取消固定' : '固定'}</button>; }
describe('Tong appearance and navigation', () => {
  it('follows the OS only in system mode and synchronizes the native color scheme', async () => {
    const user = userEvent.setup(); render(<AppearanceProvider><ThemeToggle /></AppearanceProvider>);
    media('(prefers-color-scheme: dark)', true); expect(document.documentElement).toHaveClass('dark');
    await user.click(screen.getByRole('button', { name: '浅色' }));
    expect(document.documentElement).not.toHaveClass('dark'); expect(localStorage.getItem('tong.theme')).toBe('light');
    expect(document.querySelector('meta[name="color-scheme"]')).toHaveAttribute('content', 'light');
    media('(prefers-color-scheme: dark)', false); media('(prefers-color-scheme: dark)', true);
    expect(document.documentElement).not.toHaveClass('dark');
    await user.click(screen.getByRole('button', { name: '跟随系统' }));
    expect(document.documentElement).toHaveClass('dark'); expect(localStorage.getItem('tong.theme')).toBeNull();
    expect(document.querySelector('meta[name="color-scheme"]')).toHaveAttribute('content', 'light dark');
  });
  it('restores legacy preferences and accepts cross-tab changes without overwriting them', () => {
    localStorage.setItem('tong.theme', 'dark'); localStorage.setItem('tong.sidebar', 'expanded');
    render(<AppearanceProvider><ThemeToggle /><Pin /></AppearanceProvider>);
    expect(screen.getByRole('button', { name: '取消固定' })).toBeVisible(); expect(document.documentElement).toHaveClass('dark');
    localStorage.setItem('tong.theme', 'light'); act(() => window.dispatchEvent(new StorageEvent('storage', { key: 'tong.theme' })));
    expect(screen.getByRole('button', { name: '浅色' })).toHaveAttribute('aria-pressed', 'true');
    expect(localStorage.getItem('tong.sidebar')).toBe('expanded');
  });
  it('does not fail when storage is blocked, and uses an instant fallback without View Transitions', async () => {
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked'); });
    render(<AppearanceProvider><ThemeToggle /></AppearanceProvider>);
    fireEvent.click(screen.getByRole('button', { name: '深色' }), { detail: 1 });
    expect(document.documentElement).toHaveClass('dark');
  });
  it('ignores an older deferred theme commit after a newer choice', () => {
    const callbacks: Array<() => void> = []; const skipTransition = vi.fn();
    Object.defineProperty(document, 'startViewTransition', { configurable: true, value: (callback: () => void) => { callbacks.push(callback); return { skipTransition, finished: Promise.resolve() }; } });
    render(<AppearanceProvider><ThemeToggle /></AppearanceProvider>);
    fireEvent.click(screen.getByRole('button', { name: '深色' }), { detail: 1, clientX: 40, clientY: 20 });
    fireEvent.click(screen.getByRole('button', { name: '浅色' }), { detail: 1 });
    act(() => callbacks.forEach(callback => callback()));
    expect(document.documentElement).not.toHaveClass('dark'); expect(localStorage.getItem('tong.theme')).toBe('light');
    expect(skipTransition).toHaveBeenCalled(); Reflect.deleteProperty(document, 'startViewTransition');
  });
  it('keeps keyboard and reduced-motion theme changes immediate', async () => {
    const transition = vi.fn(); Object.defineProperty(document, 'startViewTransition', { configurable: true, value: transition });
    const user = userEvent.setup(); render(<AppearanceProvider><ThemeToggle /></AppearanceProvider>);
    screen.getByRole('button', { name: '深色' }).focus(); await user.keyboard('{Enter}');
    expect(document.documentElement).toHaveClass('dark'); expect(transition).not.toHaveBeenCalled();
    media('(prefers-reduced-motion: reduce)', true);
    fireEvent.click(screen.getByRole('button', { name: '浅色' }), { detail: 1 });
    expect(transition).not.toHaveBeenCalled(); Reflect.deleteProperty(document, 'startViewTransition');
  });
  it('reconciles saved navigation while keeping overview and settings reachable', () => {
    expect(reconcileLayoutItems([{ id: 'settings', visible: false }, { id: 'removed', visible: true }, { id: 'settings', visible: true }], ['overview', 'accounts', 'settings'], ['overview', 'settings'])).toEqual([{ id: 'settings', visible: true }, { id: 'overview', visible: true }, { id: 'accounts', visible: true }]);
  });
  it('shares the pin preference and closes a mobile drawer when switching back to desktop', async () => {
    const user = userEvent.setup(); render(<AppearanceProvider><NavigationProvider><MainLayout page="overview" username="operator" live="live" onLogout={() => {}}><h1 id="page-title">页面</h1></MainLayout><Pin /></NavigationProvider></AppearanceProvider>);
    await user.click(screen.getByRole('button', { name: '固定' }));
    expect(document.querySelector('.tong-chrome-frame')).toHaveAttribute('data-pinned', 'true');
    media('(min-width: 768px)', false);
    await user.click(screen.getByRole('button', { name: '打开导航菜单' })); expect(screen.getByRole('dialog')).toBeVisible();
    media('(min-width: 768px)', true);
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(screen.getByRole('complementary', { name: '侧边栏' })).toBeVisible();
  });
});
