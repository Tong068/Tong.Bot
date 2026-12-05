import { useId, useRef, useState, type InputHTMLAttributes } from 'react';
import { Field } from './ui';
import { Button } from './tong/components/ui/button';
import { Input } from './tong/components/ui/input';
import { Eye, EyeOff } from 'lucide-react';

export function passwordError(value: string, creating = true) {
  if (creating && Array.from(value).length < 12) return '密码至少需要 12 个字符。';
  if (new TextEncoder().encode(value).length > 256) return '密码不能超过 256 字节，请缩短后重试。';
  return '';
}

export function PasswordField({ label, hint, validate, onChange, onBlur, ...props }: InputHTMLAttributes<HTMLInputElement> & { label: string; hint?: string; validate?: (value: string) => string }) {
  const id = useId(); const input = useRef<HTMLInputElement>(null);
  const [visible, setVisible] = useState(false); const [error, setError] = useState('');
  const check = (value: string) => { const message = validate?.(value) ?? ''; input.current?.setCustomValidity(message); return message; };
  return <div className="field password-control"><label htmlFor={id}>{label}</label>
    <div className="password-input"><Input {...props} ref={input} id={id} type={visible ? 'text' : 'password'} aria-invalid={!!error} aria-describedby={[hint ? `${id}-hint` : '', error ? `${id}-error` : ''].filter(Boolean).join(' ') || undefined}
      onChange={e => { check(e.target.value); setError(''); onChange?.(e); }}
      onBlur={e => { if (e.target.value) setError(check(e.target.value)); onBlur?.(e); }}
      onInvalid={e => { setError(check(e.currentTarget.value) || e.currentTarget.validationMessage); props.onInvalid?.(e); }} />
    <Button className="password-toggle" type="button" variant="ghost" size="icon" static aria-label={visible ? `隐藏${label}` : `显示${label}`} aria-pressed={visible} onClick={() => setVisible(!visible)}>{visible ? <EyeOff size={18} /> : <Eye size={18} />}</Button></div>
    {hint && <small id={`${id}-hint`}>{hint}</small>}{error && <small className="field-error" id={`${id}-error`}>{error}</small>}
  </div>;
}

export function normalizeSignUrl(value: string) {
  try { const url = new URL(value.trim()); if (/^\/api\/?$/.test(url.pathname)) url.pathname = '/'; return url.toString().replace(/\/$/, ''); }
  catch { return value.trim(); }
}
export function signUrlError(value: string) {
  if (!value.trim()) return '';
  try {
    const url = new URL(value.trim());
    if (['http:', 'https:'].includes(url.protocol) && url.hostname && !url.username && !url.password && !url.search && !url.hash && ['/', '/api', '/api/'].includes(url.pathname)) return '';
  } catch { /* Use the same field message for malformed and unsupported URLs. */ }
  return '请填写 HTTP(S) 服务根地址，不要包含账号、查询参数或接口路径。';
}
export function SignFields({ url, token, hasToken = false, savedUrl = '', onUrl, onToken }: {
  url: string; token: string; hasToken?: boolean; savedUrl?: string; onUrl: (value: string) => void; onToken: (value: string) => void;
}) {
  const input = useRef<HTMLInputElement>(null); const errorId = useId(); const [error, setError] = useState('');
  const check = (value: string) => { const message = signUrlError(value); input.current?.setCustomValidity(message); return message; };
  return <><Field label="签名 API 地址" hint="填写 Tong.sign 服务根地址，例如 http://127.0.0.1:8081"><Input ref={input} name="sign-url" type="url" required autoCapitalize="none" autoCorrect="off" spellCheck={false} value={url} aria-invalid={!!error} aria-describedby={error ? errorId : undefined}
    onChange={e => { check(e.target.value); setError(''); onUrl(e.target.value); }} onBlur={e => setError(check(e.target.value))}
    onInvalid={e => setError(check(e.currentTarget.value) || e.currentTarget.validationMessage)} /></Field>
    {error && <small className="field-error" id={errorId}>{error}</small>}
    <PasswordField label="签名 API 密钥" name="sign-token" autoComplete="off" required={!hasToken || normalizeSignUrl(url) !== normalizeSignUrl(savedUrl)} minLength={4} maxLength={256} pattern="[\x21-\x7E]{4,256}" hint={hasToken ? '已保存密钥。保持地址不变时，留空即可保留。' : '由 Tong.sign 提供，4–256 位可见 ASCII 字符。'} value={token} onChange={e => onToken(e.target.value)} /></>;
}
