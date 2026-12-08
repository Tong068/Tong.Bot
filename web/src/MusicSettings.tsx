import { useEffect, useId, useRef, useState } from 'react';
import { RefreshCw, Save } from 'lucide-react';
import { api, type MusicSettings } from './api';
import { Field, Notice, useOperation } from './ui';
import { useResource } from './workspaceData';
import { Button } from './tong/components/ui/button';
import { Input } from './tong/components/ui/input';

export function musicUrlError(value: string) {
  if (!value.trim()) return '';
  try {
    const url = new URL(value.trim());
    if (['http:', 'https:'].includes(url.protocol) && url.hostname && !url.username && !url.password && !url.hash
      && new TextEncoder().encode(value.trim()).length <= 8192 && !/[\u0000-\u001f\u007f-\u009f]/.test(value.trim())) return '';
  } catch { /* Report one actionable error for malformed endpoints. */ }
  return '请填写完整的 HTTP(S) 地址，可包含路径和查询参数，不支持用户名、密码或片段。';
}

export function MusicSettingsPanel() {
  const resource = useResource(api.musicSettings, true, 0); const op = useOperation();
  const [editing, setEditing] = useState<MusicSettings | null>(null);
  const [url, setUrl] = useState(''); const [error, setError] = useState(''); const [message, setMessage] = useState('');
  const input = useRef<HTMLInputElement>(null); const errorId = useId(); const titleId = useId();
  const changed = useRef(false);
  const install = (value: MusicSettings) => { setEditing(value); setUrl(value.musicSignUrl); setError(''); changed.current = false; input.current?.setCustomValidity(''); };
  useEffect(() => { if (resource.data && !editing) install(resource.data); }, [resource.data, editing]);
  const validate = (value: string) => { const problem = musicUrlError(value); input.current?.setCustomValidity(problem); return problem; };
  return <><div className="panel-title"><h2 id={titleId}>音乐卡片</h2><Button type="button" variant="ghost" size="sm" disabled={resource.loading || op.busy} onClick={() => void op.run(async () => {
    const next = await api.musicSettings(); resource.replace(() => next); install(next); setMessage('');
  })}><RefreshCw size={14} />重新读取</Button></div>
    <p className="form-description">设置音乐分享卡片的签名服务，对所有账号生效。保存后立即应用，重启后保留。</p>
    <Notice kind="error">{op.error || resource.error}</Notice><Notice kind="success">{message}</Notice>
    {!editing ? <p role="status">{resource.loading ? '正在读取音卡配置…' : '配置暂不可用，请重新读取。'}</p> :
      <form method="post" action="/admin/api/settings/music" aria-labelledby={titleId} aria-busy={op.busy} onSubmit={event => {
        event.preventDefault();
        const problem = validate(url); setError(problem);
        if (problem) { input.current?.reportValidity(); return; }
        void op.run(async () => {
          setMessage('');
          const next = await api.saveMusicSettings({ musicSignUrl: url.trim(), revision: editing.revision });
          resource.replace(() => next); install(next); setMessage('音卡配置已保存并应用，重启后会自动恢复。');
        });
      }}><fieldset className="form-fields" disabled={op.busy}><legend className="sr-only">音卡服务配置</legend>
        <Field label="音卡 API 地址" hint="留空使用默认服务；自定义地址可包含接口路径及 key 等查询参数。">
          <Input ref={input} name="music-sign-url" type="url" maxLength={8192} autoComplete="off" autoCapitalize="none" autoCorrect="off" spellCheck={false}
            value={url} placeholder={editing.defaultUrl} aria-invalid={!!error} aria-describedby={error ? errorId : undefined}
            onChange={event => { changed.current = true; setUrl(event.target.value); input.current?.setCustomValidity(''); setError(''); setMessage(''); op.setError(''); }}
            onBlur={() => { if (changed.current) setError(validate(url)); }}
            onInvalid={event => setError(validate(event.currentTarget.value) || event.currentTarget.validationMessage)} />
        </Field>
        {error && <small id={errorId} className="field-error">{error}</small>}
        <p className="muted break-all">默认地址：{editing.defaultUrl}</p>
        <div className="form-actions"><Button type="button" variant="outline" onClick={() => { setUrl(''); setError(''); setMessage('已恢复默认地址，保存后生效。'); op.setError(''); input.current?.setCustomValidity(''); }}>恢复默认地址</Button>
          <Button type="submit" disabled={op.busy}><Save size={16} />{op.busy ? '正在保存…' : '保存音卡配置'}</Button></div>
      </fieldset></form>}
  </>;
}
