import type { ReactNode } from 'react';
import { Modal, Notice, useOperation } from '@/ui';
import { Button } from './ui/button';
export function ConfirmDialog({ open, onOpenChange, title, description, confirmText = '确认', destructive, onConfirm }: {
  open: boolean; onOpenChange: (open: boolean) => void; title: string; description?: ReactNode; confirmText?: string; destructive?: boolean; onConfirm: () => void | Promise<void>;
}) {
  const op = useOperation();
  return open ? <Modal title={title} onClose={() => onOpenChange(false)}><p>{description}</p><Notice kind="error">{op.error}</Notice><div className="form-actions"><Button variant="outline" autoFocus disabled={op.busy} onClick={() => onOpenChange(false)}>取消</Button><Button variant={destructive ? 'destructive' : 'default'} disabled={op.busy} onClick={() => void op.run(async () => { await onConfirm(); onOpenChange(false); })}>{op.busy ? '执行中…' : confirmText}</Button></div></Modal> : null;
}
