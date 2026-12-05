import { Children, cloneElement, useEffect, useId, useRef, useState, type ReactElement, type ReactNode } from 'react';
import { Check, Copy, X } from 'lucide-react';
import { errorText } from './api';

export function Field({ label, hint, children }: { label: string; hint?: string; children: ReactElement<{ id?: string; 'aria-describedby'?: string }> }) {
  const generated = useId(); const id = children.props.id ?? generated;
  const described = [children.props['aria-describedby'], hint ? `${id}-hint` : ''].filter(Boolean).join(' ');
  return <div className="field"><label htmlFor={id}>{label}</label>{cloneElement(Children.only(children), { id, 'aria-describedby': described || undefined })}{hint && <small id={`${id}-hint`}>{hint}</small>}</div>;
}
export function Notice({ children, kind = 'info' }: { children?: ReactNode; kind?: 'info' | 'error' | 'success' | 'warning' }) {
  return children ? <div className={`notice ${kind}`} role={kind === 'error' ? 'alert' : 'status'}>{children}</div> : null;
}
export function Badge({ children, tone = 'neutral' }: { children: ReactNode; tone?: 'neutral' | 'good' | 'bad' | 'warn' }) {
  return <span className={`badge ${tone}`}>{children}</span>;
}
export function Empty({ title, children }: { title: string; children: ReactNode }) {
  return <div className="empty"><h3>{title}</h3><p>{children}</p></div>;
}
export function Modal({ title, children, onClose, wide = false, drawer = false }: { title: string; children: ReactNode; onClose: () => void; wide?: boolean; drawer?: boolean }) {
  const ref = useRef<HTMLDialogElement>(null); const titleId = useId();
  // Capture before React commits autofocus inside the dialog.
  const opener = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  const close = useRef(onClose); close.current = onClose;
  useEffect(() => {
    const dialog = ref.current!;
    const listener = () => { dialog.returnValue = ''; close.current(); };
    dialog.addEventListener('close', listener); dialog.showModal();
    return () => {
      dialog.removeEventListener('close', listener); dialog.close();
      queueMicrotask(() => {
        if (!dialog.isConnected && opener.current?.isConnected && !document.querySelector('dialog[open]')) opener.current.focus();
      });
    };
  }, []);
  return <dialog ref={ref} className={`modal${wide ? ' wide' : ''}${drawer ? ' drawer' : ''}`} aria-labelledby={titleId}>
    <header className="modal-heading"><h1 id={titleId}>{title}</h1><button type="button" className="icon-button" aria-label="关闭窗口" onClick={() => ref.current?.close()}><X size={20} /></button></header>{children}
  </dialog>;
}
export function useOperation() {
  const [busy, setBusy] = useState(false); const [error, setError] = useState(''); const running = useRef(false);
  async function run(task: () => Promise<void>) {
    if (running.current) return false;
    running.current = true; setBusy(true); setError('');
    try { await task(); return true; } catch (e) { setError(errorText(e)); return false; }
    finally { running.current = false; setBusy(false); }
  }
  return { busy, error, run, setError };
}
export function CopyButton({ text, label = '复制' }: { text: string; label?: string }) {
  const [copied, setCopied] = useState(false); const [error, setError] = useState('');
  useEffect(() => { if (copied) { const timer = setTimeout(() => setCopied(false), 1800); return () => clearTimeout(timer); } }, [copied]);
  return <span className="copy-control"><button type="button" className="small" onClick={async () => {
    try { await navigator.clipboard.writeText(text); setCopied(true); setError(''); }
    catch { setError('复制失败，请选中文本复制。'); }
  }}>{copied ? <Check size={14} /> : <Copy size={14} />}{copied ? '已复制' : label}</button>{error && <small role="status">{error}</small>}</span>;
}
export function JsonView({ value, label = '复制 JSON' }: { value: unknown; label?: string }) {
  const text = JSON.stringify(value, null, 2) ?? '';
  return <div className="json-view"><div className="json-tools"><CopyButton text={text} label={label} /></div><pre tabIndex={0}>{text}</pre></div>;
}
export function timeLabel(time: string) {
  const date = new Date(time); return Number.isNaN(date.getTime()) ? time : date.toLocaleTimeString('zh-CN', { hour12: false });
}
