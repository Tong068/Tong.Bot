// Resolution and reveal adapted from SnowLuma ThemeContext. See web/licenses/SnowLuma-LICENSE.txt.
import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { flushSync } from 'react-dom';
import { MotionConfig } from 'motion/react';

export type ThemeMode = 'system' | 'light' | 'dark';
type Point = { x: number; y: number };
const THEME_KEY = 'tong.theme';
const SIDEBAR_KEY = 'tong.sidebar';
const read = (key: string) => { try { return localStorage.getItem(key); } catch { return null; } };
const modeOf = (value: string | null): ThemeMode => value === 'light' || value === 'dark' ? value : 'system';
const systemTheme = (): 'light' | 'dark' => window.matchMedia?.('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
const initial = () => ({ mode: modeOf(read(THEME_KEY)), sidebarPinned: read(SIDEBAR_KEY) === 'expanded' });
type Appearance = ReturnType<typeof initial>;
const Context = createContext<{
  appearance: Appearance; mode: ThemeMode; resolved: 'light' | 'dark';
  setMode: (mode: ThemeMode, point?: Point) => void;
  setAppearance: (patch: Partial<Appearance>, point?: Point) => void;
}>({ appearance: { mode: 'system', sidebarPinned: false }, mode: 'system', resolved: 'light', setMode() {}, setAppearance() {} });

export function AppearanceProvider({ children }: { children: ReactNode }) {
  const [appearance, setState] = useState(initial);
  const latest = useRef(appearance);
  const [system, setSystem] = useState(systemTheme);
  const transition = useRef<ViewTransition | null>(null);
  const revision = useRef(0);
  const resolved = appearance.mode === 'system' ? system : appearance.mode;
  useLayoutEffect(() => {
    const root = document.documentElement;
    root.classList.toggle('dark', resolved === 'dark');
    root.dataset.theme = appearance.mode;
    root.dataset.resolvedTheme = resolved;
    document.querySelector('meta[name="color-scheme"]')?.setAttribute('content', appearance.mode === 'system' ? 'light dark' : appearance.mode);
  }, [appearance.mode, resolved]);
  useEffect(() => {
    const media = window.matchMedia('(prefers-color-scheme: dark)');
    const update = () => setSystem(media.matches ? 'dark' : 'light');
    update(); media.addEventListener('change', update);
    const sync = (event: StorageEvent) => {
      if (event.key && ![THEME_KEY, SIDEBAR_KEY].includes(event.key)) return;
      revision.current++; transition.current?.skipTransition();
      latest.current = initial(); setState(latest.current);
    };
    window.addEventListener('storage', sync);
    return () => { media.removeEventListener('change', update); window.removeEventListener('storage', sync); revision.current++; transition.current?.skipTransition(); };
  }, []);
  const setAppearance = (patch: Partial<Appearance>, point?: Point) => {
    const previous = latest.current;
    const next = { ...previous, ...patch };
    if (previous.mode === next.mode && previous.sidebarPinned === next.sidebarPinned) return;
    latest.current = next;
    const id = ++revision.current;
    transition.current?.skipTransition();
    try {
      if (patch.mode !== undefined) {
        if (next.mode === 'system') localStorage.removeItem(THEME_KEY);
        else localStorage.setItem(THEME_KEY, next.mode);
      }
      if (patch.sidebarPinned !== undefined) localStorage.setItem(SIDEBAR_KEY, next.sidebarPinned ? 'expanded' : 'collapsed');
    } catch { /* A blocked preference store must not prevent switching the UI. */ }
    const apply = () => { if (id === revision.current) setState(next); };
    const nextResolved = next.mode === 'system' ? systemTheme() : next.mode;
    // Keyboard, OS changes and reduced motion are immediate. A pointer theme
    // change uses SnowLuma's circular reveal from its click point.
    if (!point || nextResolved === resolved || document.visibilityState === 'hidden' || window.matchMedia('(prefers-reduced-motion: reduce)').matches || !document.startViewTransition) {
      apply(); return;
    }
    const root = document.documentElement;
    root.style.setProperty('--vt-x', `${point.x}px`); root.style.setProperty('--vt-y', `${point.y}px`);
    root.style.setProperty('--vt-r', `${Math.hypot(Math.max(point.x, innerWidth - point.x), Math.max(point.y, innerHeight - point.y))}px`);
    try {
      transition.current = document.startViewTransition(() => flushSync(apply));
      void transition.current.finished.catch(() => {});
    } catch { apply(); }
  };
  return <Context value={{ appearance, mode: appearance.mode, resolved, setAppearance, setMode: (mode, point) => setAppearance({ mode }, point) }}><MotionConfig reducedMotion="user">{children}</MotionConfig></Context>;
}
export function useTheme() { return useContext(Context); }
