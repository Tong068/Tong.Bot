import type { HTMLAttributes } from 'react';
import { cn } from '@/tong/lib/utils';
// Native scrolling adapter for the upstream sidebar; no custom scrollbar dependency.
export function ScrollArea({ children, className, viewportClassName: _viewport, ...props }: HTMLAttributes<HTMLDivElement> & { viewportClassName?: string }) {
  return <div {...props} className={cn('overflow-y-auto overscroll-contain', className)}>{children}</div>;
}
