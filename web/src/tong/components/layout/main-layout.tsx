// Adapted from SnowLuma main-layout and top-bar. See web/licenses/SnowLuma-LICENSE.txt.
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { motion, useReducedMotion } from 'motion/react';
import { LogOut, Menu } from 'lucide-react';
import { useTheme } from '@/appearance';
import type { Page } from '@/navigation';
import { ThemeToggle } from '@/tong/components/theme-toggle';
import { Sidebar, NAV_ITEMS as SOURCE_NAV } from './sidebar';
import { NavigationDrawer } from './navigation-drawer';
import { useDesktopSidebar } from '@/tong/hooks/use-media-query';
import { useLayout } from '@/tong/contexts/NavigationContext';
import './shell.css';
export const NAV_ITEMS = SOURCE_NAV.map(item => ({ id: item.to, title: item.label }));
export function MainLayout({ page, username, live, onLogout, children }: {
  page: Page; username: string; live: string; accountCount?: number; onLogout: () => void; children: ReactNode;
}) {
  const desktop = useDesktopSidebar(); const reduce = useReducedMotion();
  const { appearance } = useTheme(); const { editing, setEditing } = useLayout();
  const [hovered, setHovered] = useState(false); const [focused, setFocused] = useState(false);
  const [mobileOpen, setMobileOpen] = useState(false); const [keyboard, setKeyboard] = useState(false);
  const previousPage = useRef(page); const content = useRef<HTMLElement>(null);
  const expanded = editing || appearance.sidebarPinned;
  const collapsed = !expanded && !hovered && !focused;
  const meta = SOURCE_NAV.find(item => item.to === page); const Icon = meta?.icon;
  useEffect(() => { setHovered(false); setFocused(false); setMobileOpen(false); }, [desktop]);
  useEffect(() => { if (editing && !desktop) setMobileOpen(true); }, [editing, desktop]);
  useEffect(() => {
    if (previousPage.current === page) return;
    previousPage.current = page;
    setFocused(false);
    if (!keyboard) return;
    const focusTitle = () => {
      const title = document.getElementById('page-title');
      if (!title?.getClientRects().length) return false;
      title?.focus({ preventScroll: true });
      return !!title;
    };
    if (focusTitle()) return;
    // A first visit may suspend while its route chunk loads. Move focus to the
    // destination heading once it mounts, and cancel when navigation changes.
    content.current?.focus({ preventScroll: true });
    const observer = new MutationObserver(() => { if (focusTitle()) observer.disconnect(); });
    if (content.current) observer.observe(content.current, { childList: true, subtree: true, attributes: true, attributeFilter: ['style', 'hidden'] });
    return () => observer.disconnect();
  }, [page, keyboard]);
  const close = () => { setMobileOpen(false); setEditing(false); };
  return <div className="tong-chrome-frame" data-desktop={desktop} data-pinned={expanded} data-keyboard={keyboard || focused}
    onPointerDownCapture={() => setKeyboard(false)} onKeyDownCapture={() => setKeyboard(true)}>
    <a className="skip-link" href="#page-title" onClick={event => { event.preventDefault(); document.getElementById('page-title')?.focus(); }}>跳转到主要内容</a>
    {desktop && <motion.aside aria-label="侧边栏" data-ui-surface="sidebar" className="tong-desktop-sidebar" initial={false}
      animate={{ width: collapsed ? 64 : 248 }} transition={reduce || focused || keyboard ? { duration: 0 } : { duration: .26, ease: [.4, 0, .1, 1] }}
      onMouseEnter={() => setHovered(true)} onMouseLeave={() => setHovered(false)}
      onFocusCapture={event => { if ((event.target as HTMLElement).matches(':focus-visible')) setFocused(true); }}
      onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget as Node)) setFocused(false); }}>
      <div className="h-full w-[248px]"><Sidebar page={page} collapsed={collapsed} keyboard={keyboard || focused} /></div>
    </motion.aside>}
    <div className="workspace tong-canvas" data-ui-surface="canvas">
      <header className="tong-topbar" data-ui-surface="chrome">
        {!desktop && <button type="button" className="tong-topbar-control" aria-label="打开导航菜单" aria-expanded={mobileOpen} aria-controls="tong-navigation-drawer" onClick={() => setMobileOpen(true)}><Menu size={20} /></button>}
        <div className="tong-page-label">{Icon && <Icon className="tong-page-icon" size={16} />}<span className="tong-page-title" title={meta?.label}>{meta?.label}</span><span className="tong-page-description">{meta?.description}</span></div>
        <div className="tong-topbar-actions"><span className={`tong-live-status ${live === 'live' ? 'is-live' : ''}`} title={username}><span className="status-dot" />{live === 'live' ? '已连接' : live === 'closed' ? '已断开' : '连接中'}</span><ThemeToggle /><button type="button" className="tong-topbar-control" aria-label="退出管理登录" title={`退出管理登录 · ${username}`} onClick={onLogout}><LogOut size={17} /></button></div>
      </header>
      <main ref={content} tabIndex={-1} className={`main-content tong-content page-${page}`}>{children}</main>
    </div>
    {!desktop && mobileOpen && <NavigationDrawer onClose={close}><Sidebar page={page} keyboard={keyboard} onItemClick={close} /></NavigationDrawer>}
  </div>;
}
