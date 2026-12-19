import { useId, type CSSProperties } from 'react';

/** Tong.Bot 专属几何品牌徽标：将通信节点与字母 T 几何融合 */
export function BrandMark({ size = 34, className = '' }: { size?: number; className?: string }) {
  const uid = useId().replace(/:/g, '');
  const gradId = `tong-brand-grad-${uid}`;
  const shineId = `tong-brand-shine-${uid}`;
  return (
    <span
      className={`tong-brand-mark ${className}`.trim()}
      style={{ width: size, height: size }}
      aria-hidden="true"
    >
      <svg viewBox="0 0 36 36" width={size} height={size} fill="none">
        <defs>
          <linearGradient id={gradId} x1="2" y1="2" x2="34" y2="34" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="var(--brand-grad-start)" />
            <stop offset="100%" stopColor="var(--brand-grad-end)" />
          </linearGradient>
          <linearGradient id={shineId} x1="6" y1="4" x2="26" y2="30" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="white" stopOpacity="0.34" />
            <stop offset="55%" stopColor="white" stopOpacity="0.06" />
            <stop offset="100%" stopColor="white" stopOpacity="0" />
          </linearGradient>
        </defs>
        <rect x="1" y="1" width="34" height="34" rx="10" fill={`url(#${gradId})`} />
        <rect x="1.5" y="1.5" width="33" height="33" rx="9.5" stroke={`url(#${shineId})`} strokeWidth="1" />
        <path
          d="M10.5 12.25C10.5 11.2835 11.2835 10.5 12.25 10.5H23.75C24.7165 10.5 25.5 11.2835 25.5 12.25C25.5 13.2165 24.7165 14 23.75 14H19.75V24.75C19.75 25.7165 18.9665 26.5 18 26.5C17.0335 26.5 16.25 25.7165 16.25 24.75V14H12.25C11.2835 14 10.5 13.2165 10.5 12.25Z"
          fill="white"
        />
        <circle cx="24.5" cy="23.5" r="2.25" fill="white" fillOpacity="0.92" />
      </svg>
    </span>
  );
}

const AVATAR_HUES = [268, 240, 212, 168, 314, 26, 194, 288];

/** 根据账号标识生成稳定柔和的渐变头像色调 */
export function avatarStyle(seed: string): CSSProperties {
  let hash = 0;
  for (let i = 0; i < seed.length; i++) hash = (hash * 31 + seed.charCodeAt(i)) >>> 0;
  const hue = AVATAR_HUES[hash % AVATAR_HUES.length];
  return { '--avatar-h': `${hue}` } as CSSProperties;
}
