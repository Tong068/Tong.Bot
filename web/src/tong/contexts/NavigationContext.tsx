// Navigation reconciliation adapted from SnowLuma LayoutContext. See web/licenses/SnowLuma-LICENSE.txt.
import { createContext, useContext, useEffect, useState, type ReactNode } from 'react';
export interface UiLayoutItem { id: string; visible: boolean }
const KEY = 'tong.navigation';
const KNOWN = ['overview', 'accounts', 'nodes', 'logs', 'debug', 'settings'];
export function reconcileLayoutItems(stored: UiLayoutItem[] | undefined, known: readonly string[], pinned: readonly string[] = []): UiLayoutItem[] {
  const seen = new Set<string>(); const result: UiLayoutItem[] = [];
  for (const item of Array.isArray(stored) ? stored : []) {
    if (!item || !known.includes(item.id) || seen.has(item.id)) continue;
    seen.add(item.id); result.push({ id: item.id, visible: pinned.includes(item.id) || item.visible !== false });
  }
  for (const id of known) if (!seen.has(id)) result.push({ id, visible: true });
  return result;
}
function read() {
  try { return reconcileLayoutItems(JSON.parse(localStorage.getItem(KEY) ?? '[]'), KNOWN, ['overview', 'settings']); }
  catch { return reconcileLayoutItems([], KNOWN); }
}
const Context = createContext({ navItems: reconcileLayoutItems([], KNOWN), setNavItems: (_: UiLayoutItem[]) => {}, editing: false, setEditing: (_: boolean) => {}, reset: () => {} });
export function NavigationProvider({ children }: { children: ReactNode }) {
  const [navItems, update] = useState(read); const [editing, setEditing] = useState(false);
  const setNavItems = (items: UiLayoutItem[]) => {
    const next = reconcileLayoutItems(items, KNOWN, ['overview', 'settings']); update(next);
    try { localStorage.setItem(KEY, JSON.stringify(next)); } catch { /* Local preference is optional. */ }
  };
  useEffect(() => { const sync = (event: StorageEvent) => { if (!event.key || event.key === KEY) update(read()); }; window.addEventListener('storage', sync); return () => window.removeEventListener('storage', sync); }, []);
  return <Context value={{ navItems, setNavItems, editing, setEditing, reset: () => setNavItems([]) }}>{children}</Context>;
}
export function useLayout() { return useContext(Context); }
