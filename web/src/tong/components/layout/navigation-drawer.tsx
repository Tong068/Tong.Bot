import { useEffect, useRef, useState, type ReactNode } from 'react';
import { X } from 'lucide-react';
// SnowLuma's left Sheet presentation, backed by native dialog focus and modality.
export function NavigationDrawer({ children, onClose }: { children: ReactNode; onClose: () => void }) {
  const ref = useRef<HTMLDialogElement>(null); const [closing, setClosing] = useState(false);
  const opener = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  const latest = useRef(onClose); latest.current = onClose;
  useEffect(() => {
    const dialog = ref.current!; const closed = () => latest.current();
    dialog.addEventListener('close', closed); dialog.showModal();
    return () => { dialog.removeEventListener('close', closed); dialog.close(); queueMicrotask(() => { if (!dialog.isConnected && opener.current?.isConnected && !document.querySelector('dialog[open]')) opener.current.focus(); }); };
  }, []);
  useEffect(() => {
    if (!closing) return;
    const timeout = setTimeout(() => latest.current(), window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 220);
    return () => clearTimeout(timeout);
  }, [closing]);
  return <dialog id="tong-navigation-drawer" ref={ref} className="tong-navigation-drawer" aria-label="导航菜单" data-closing={closing}
    onCancel={event => { event.preventDefault(); latest.current(); }}
    onClick={event => { if (event.target === event.currentTarget) { const bounds = event.currentTarget.getBoundingClientRect(); if (event.clientX < bounds.left || event.clientX > bounds.right || event.clientY < bounds.top || event.clientY > bounds.bottom) setClosing(true); } }}>
    <button type="button" autoFocus className="tong-drawer-close" aria-label="关闭导航菜单" onClick={event => { if (event.detail === 0) latest.current(); else setClosing(true); }}><X size={18} /></button>
    {children}
  </dialog>;
}
