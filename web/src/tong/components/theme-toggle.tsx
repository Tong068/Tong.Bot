// Adapted from SnowLuma. Copyright (C) 2026 SnowLumaDevs. See web/licenses/SnowLuma-LICENSE.txt.
import { useId, useState } from 'react';
import { Monitor, Moon, Sun } from 'lucide-react';
import { motion, useReducedMotion } from 'motion/react';
import { useTheme } from '@/appearance';
import { cn } from '@/tong/lib/utils';
// Auth loads independently of the workspace, but shares these control/reveal styles.
import './layout/shell.css';

const OPTIONS = [
  { mode: 'system', icon: Monitor, label: '跟随系统' },
  { mode: 'light', icon: Sun, label: '浅色' },
  { mode: 'dark', icon: Moon, label: '深色' },
] as const;
export function ThemeToggle({ className }: { className?: string }) {
  const { mode, resolved, setMode } = useTheme();
  const id = useId(); const reduced = useReducedMotion(); const [keyboard, setKeyboard] = useState(false);
  return <div role="group" aria-label="外观" className={cn('tong-theme-toggle relative inline-flex shrink-0 items-center rounded-full border border-border bg-card/60 p-0 shadow-xs md:p-0.5', className)}>
    {OPTIONS.map(({ mode: value, icon: Icon, label }) => <button key={value} type="button" title={value === 'system' ? `${label}（当前${resolved === 'dark' ? '深色' : '浅色'}）` : label} aria-label={label} aria-pressed={mode === value}
      onClick={event => { setKeyboard(event.detail === 0); setMode(value, event.detail ? { x: event.clientX, y: event.clientY } : undefined); }}
      className={cn('relative flex size-[44px] items-center justify-center rounded-full transition-[color,scale] duration-150 ease-out active:scale-[0.96] motion-reduce:active:scale-100 md:size-10 cursor-pointer', mode === value ? 'text-primary-foreground' : 'text-muted-foreground hover:text-foreground')}>
      {mode === value && <motion.span layoutId={reduced || keyboard ? undefined : `theme-toggle-${id}`} className="absolute inset-[8px] rounded-full bg-primary md:inset-1.5" transition={reduced || keyboard ? { duration: 0 } : { type: 'spring', stiffness: 380, damping: 30 }} />}
      <Icon className="relative z-10 size-3.5" />
    </button>)}
  </div>;
}
