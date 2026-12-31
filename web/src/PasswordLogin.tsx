import { useEffect, useEffectEvent, useRef, useState } from 'react';
import { KeyRound, MessageSquareText, QrCode, RefreshCw, ShieldCheck, Smartphone } from 'lucide-react';
import { QRCodeSVG } from 'qrcode.react';
import { api, errorText, statusError, type LoginAnswer, type LoginChallenge } from './api';
import { stateName } from './display';
import { PasswordField, passwordError } from './FormFields';
import { Input } from './tong/components/ui/input';
import { CopyButton, Field, Modal, Notice, useOperation } from './ui';
import type { InstanceStatus } from './types';
import captchaDocument from './qq-captcha.html?raw';

// A static data: document has an opaque origin even with allow-same-origin.
// That flag lets Tencent's nested frame keep its own origin. Never substitute
// srcDoc or a same-origin URL here, or the SDK could read the admin page.
const captchaFrameSrc = `data:text/html;charset=utf-8,${encodeURIComponent(captchaDocument)}`;

export function waitingForVerification(state: string) {
  return ['waiting-for-captcha', 'waiting-for-sms-request', 'waiting-for-sms-action', 'waiting-for-sms',
    'waiting-for-uplink-sms', 'waiting-for-verify-uin', 'waiting-for-device-choice', 'waiting-for-device'].includes(state);
}

function trustedUrl(value: string) {
  try {
    if (value.length > 8192 || /[\x00-\x1f\x7f]/.test(value)) return null;
    const url = new URL(value);
    return url.protocol === 'https:' && !url.username && !url.password && !url.port && url.hostname.endsWith('.qq.com') ? url : null;
  } catch { return null; }
}

type Submit = (answer: LoginAnswer) => void;

function fitDeviceQr(svg: SVGSVGElement | null) {
  const modules = svg?.viewBox?.baseVal.width;
  if (svg && modules) svg.style.inlineSize = `round(down, 100%, min(100%, ${modules}px))`;
}

function VerificationQr({ challenge }: {
  challenge: Extract<LoginChallenge, { kind: 'device' }>;
}) {
  const url = trustedUrl(challenge.url);
  if (!url || url.hostname !== 'accounts.qq.com' || url.href.includes('#')
    || !['/verify', '/safe/scanresult'].includes(url.pathname)
    || url.href.length > 2953 || url.searchParams.getAll('str_url').length !== 1
    || !url.searchParams.get('str_url')) {
    return <Notice kind="error">QQ 返回的新设备二维码无效，请取消本次登录后重试。</Notice>;
  }
  return <div className="qr-content">
    <p>请用手机 QQ 扫描二维码并确认新设备；系统会等待 QQ 返回确认结果。</p>
    <div className="qr-frame">
      <QRCodeSVG ref={fitDeviceQr} value={url.href} size={240} marginSize={4} bgColor="transparent"
        role="img" aria-label="手机 QQ 新设备验证二维码" />
    </div>
    <p className="muted" role="status">验证通过后将自动继续登录。请勿关闭此窗口。</p>
  </div>;
}

function HumanCaptcha({ challenge, submit, busy }: {
  challenge: Extract<LoginChallenge, { kind: 'captcha' }>; submit: Submit; busy: boolean;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [revision, setRevision] = useState(0);
  const url = trustedUrl(challenge.url);
  const params = url?.searchParams;
  const appId = params?.get('aid') || (params?.has('fromOldPc') ? '1' : '2081081773');
  const onResult = useEffectEvent((event: MessageEvent) => {
    if (busy || !frame.current || event.source !== frame.current.contentWindow || event.origin !== 'null') return;
    const result = event.data;
    if (result?.type !== 'tong-captcha-result' || typeof result.ticket !== 'string' || typeof result.randstr !== 'string') return;
    if (!result.ticket || !result.randstr || result.ticket.startsWith('terror_')) return;
    submit({ kind: 'captcha', ticket: result.ticket, randstr: result.randstr });
  });
  useEffect(() => {
    const receive = (event: MessageEvent) => onResult(event);
    window.addEventListener('message', receive);
    return () => window.removeEventListener('message', receive);
  }, []);
  if (!url || !params?.get('sid') || !/^\d{1,16}$/.test(appId)) return <Notice kind="error">无法识别腾讯验证链接，请重新登录。</Notice>;
  return <>
    <div className="verification-heading">
      <span><ShieldCheck size={18} />请按提示滑动或点选</span>
      <button className="small" type="button" disabled={busy} onClick={() => setRevision(value => value + 1)}><RefreshCw size={14} />刷新验证码</button>
    </div>
    <iframe key={revision} ref={frame} className="qq-captcha" title="腾讯人机验证码" sandbox="allow-scripts allow-same-origin"
      referrerPolicy="no-referrer" src={captchaFrameSrc} onLoad={event => {
        const target = event.currentTarget;
        // Send only to the initial static document, never after a navigation.
        if (target !== frame.current || target.dataset.started) return;
        target.dataset.started = 'true';
        target.contentWindow?.postMessage({
          type: 'tong-captcha-start', appId, uin: String(challenge.uin),
          sid: params.get('sid'), loginAppId: params.get('login_appid'),
        }, '*');
      }} />
    <p className="muted" role="status">{busy ? '正在提交验证结果…' : '验证通过后将自动继续登录。'}</p>
    <details>
      <summary>验证码无法显示？</summary>
      <p>可在新窗口<a href={url.href} target="_blank" rel="noopener noreferrer">打开 QQ 验证页</a>。如果页面提供验证结果，请填入下方两项。</p>
      <form onSubmit={event => {
        event.preventDefault();
        const fields = new FormData(event.currentTarget);
        submit({kind: 'captcha', ticket: String(fields.get('ticket')).trim(), randstr: String(fields.get('randstr')).trim()});
        event.currentTarget.reset();
      }}>
        <Field label="Ticket"><input name="ticket" required maxLength={8192} autoComplete="off" spellCheck={false} /></Field>
        <Field label="Randstr"><input name="randstr" required maxLength={256} autoComplete="off" spellCheck={false} /></Field>
        <button className="primary" disabled={busy}>提交验证结果</button>
      </form>
    </details>
  </>;
}

function SmsIssue({ challenge, submit, busy, now }: {
  challenge: Extract<LoginChallenge, { kind: 'sms_issue' }>; submit: Submit; busy: boolean; now: number;
}) {
  const { stage, method, remoteCode, message, retryAt } = challenge;
  const step = {
    query_verify_list: '查询验证方式',
    query_verify_method: '查询新设备验证方式',
    check_verify_type: '确认短信验证方式',
    submit_verify_uin: '核对 QQ 号',
    get_security_sms: method === 'receive' ? '获取短信验证码' : '获取要发送的短信',
    check_security_sms: method === 'receive' ? '核对短信验证码' : '确认短信送达',
  }[stage];
  const reason = remoteCode === 4 ? 'QQ 已中断本次短信验证。'
    : remoteCode === 2 ? 'QQ 要求进一步验证身份。' : 'QQ 未能完成本次请求。';
  const retry = stage === 'get_security_sms' && remoteCode === 3 && retryAt !== undefined;
  const seconds = retry ? Math.max(0, Math.ceil((retryAt - now) / 1000)) : 0;
  return <>
    <Notice kind="warning">
      <strong>{reason}</strong>
      {message && <div>{message}</div>}
    </Notice>
    <p className="muted">{step}（QQ 返回码 {remoteCode}）</p>
    <div className="verification-actions">
      {retry ? <button className="primary" disabled={busy || seconds > 0} onClick={() => submit({ kind: 'retry_sms' })}>
        {seconds ? `${seconds} 秒后重试` : method === 'receive' ? '重新获取短信验证码' : '重新获取短信内容'}
      </button> : <button className="primary" disabled={busy} onClick={() => submit({ kind: 'dismiss_sms' })}>返回密码登录</button>}
    </div>
  </>;
}

function UplinkSms({ challenge, submit, busy, now }: {
  challenge: Extract<LoginChallenge, { kind: 'uplink_sms' }>; submit: Submit; busy: boolean; now: number;
}) {
  const { phoneNum, sendTo, sms, retryAt } = challenge;
  if (typeof sendTo !== 'string' || !/^\+?[0-9]{3,32}$/.test(sendTo)
    || typeof sms !== 'string' || !sms.trim() || new TextEncoder().encode(sms).length > 4096
    || /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(sms)) {
    return <Notice kind="error">QQ 返回的短信信息不完整，请取消本次登录后重试。</Notice>;
  }
  const seconds = Math.max(0, Math.ceil((retryAt - now) / 1000));
  return <div className="uplink-sms">
    <p>请用绑定手机{phoneNum && <strong> {phoneNum} </strong>}发送以下短信。双卡手机请选对 SIM 卡。</p>
    <dl>
      <div>
        <dt>收件号码</dt>
        <dd><bdi dir="ltr">{sendTo}</bdi><CopyButton text={sendTo} label="复制号码" /></dd>
      </div>
      <div>
        <dt>短信内容</dt>
        <dd><bdi dir="ltr">{sms}</bdi><CopyButton text={sms} label="复制内容" /></dd>
      </div>
    </dl>
    <p className="muted"><a href={`sms:${sendTo}?body=${encodeURIComponent(sms)}`} rel="noreferrer">打开短信应用</a>，核对后手动发送。</p>
    {retryAt > 0 && <p role="status">{challenge.message || 'QQ 暂未确认收到短信，请稍后再检查，无需重复发送。'}</p>}
    <div className="verification-actions">
      <button className="primary" disabled={busy || seconds > 0} onClick={() => submit({ kind: 'check_uplink' })}>
        {busy ? '正在检查…' : seconds ? `${seconds} 秒后再次检查` : retryAt > 0 ? '再次检查' : '已发送短信，点击验证'}
      </button>
    </div>
  </div>;
}

function VerificationForm({ challenge, submit, busy }: { challenge: LoginChallenge; submit: Submit; busy: boolean }) {
  const [now, setNow] = useState(Date.now);
  const [code, setCode] = useState('');
  useEffect(() => {
    const timer = setTimeout(() => setNow(Date.now()), Math.max(0, challenge.expiresAt - Date.now()));
    const countdown = ['sms', 'uplink_sms', 'sms_issue'].includes(challenge.kind) ? setInterval(() => setNow(Date.now()), 1000) : undefined;
    return () => { clearTimeout(timer); clearInterval(countdown); };
  }, [challenge.kind, challenge.expiresAt]);
  if (now >= challenge.expiresAt) return <Notice kind="warning">验证已过期，请重新登录。</Notice>;
  if (challenge.kind === 'sms_issue') return <SmsIssue challenge={challenge} submit={submit} busy={busy} now={now} />;
  if (challenge.kind === 'uplink_sms') return <UplinkSms challenge={challenge} submit={submit} busy={busy} now={now} />;
  if (challenge.kind === 'captcha') return <HumanCaptcha challenge={challenge} submit={submit} busy={busy} />;
  if (challenge.kind === 'device') return <VerificationQr challenge={challenge} />;
  if (challenge.kind === 'device_choice') return <div className="verification-methods">
    <button disabled={busy} onClick={() => submit({ kind: 'device' })}>
      <QrCode size={21} /><span>手机 QQ 扫码确认<small>仅用于确认本次新设备登录，确认结果由 QQ 自动返回。</small></span>
    </button>
    {challenge.sms && <button disabled={busy} onClick={() => submit({ kind: 'choose_sms' })}>
      <MessageSquareText size={21} /><span>短信验证<small>按 QQ 提供的方式继续验证。</small></span>
    </button>}
  </div>;
  if (challenge.kind === 'verify_uin') return <form onSubmit={event => {
    event.preventDefault();
    const uin = String(new FormData(event.currentTarget).get('uin')).trim();
    submit({ kind: 'verify_uin', uin });
  }}>
    <p>QQ 要求先核对账号。请再次输入本次登录的 QQ 号，核对通过后将显示要发送的短信。</p>
    <Field label="QQ 号">
      <Input name="uin" autoFocus autoComplete="off" inputMode="numeric" pattern="[1-9][0-9]{3,9}"
        required maxLength={10} disabled={busy} placeholder="再次输入 QQ 号" />
    </Field>
    <div className="verification-actions">
      <button className="primary" disabled={busy}>核对并查看短信</button>
    </div>
  </form>;
  if (challenge.kind === 'sms_request') return <>
    <p>请使用绑定手机{challenge.phoneNum && <strong> {challenge.phoneNum} </strong>}完成验证。</p>
    <div className="verification-actions">
      {challenge.uplink && <button disabled={busy} onClick={() => submit({ kind: 'request_uplink' })}><MessageSquareText size={16} />主动发送短信</button>}
      {challenge.receive && <button className="primary" disabled={busy} onClick={() => submit({kind: 'send_sms'})}><Smartphone size={16} />获取短信验证码</button>}
    </div>
  </>;
  if (challenge.kind !== 'sms') return <Notice kind="error">暂不支持此验证方式，请取消本次登录。</Notice>;
  const seconds = Math.max(0, Math.ceil((challenge.resendAt - now) / 1000));
  return <form onSubmit={event => {
    event.preventDefault();
    if (/^\d{6}$/.test(code)) { submit({ kind: 'sms', code }); setCode(''); }
  }}>
    <p>请输入绑定手机{challenge.phoneNum && <strong> {challenge.phoneNum} </strong>}收到的 6 位验证码。</p>
    {challenge.invalid && <Notice kind="error">{challenge.message || '验证码不正确，请核对后重新输入。'}</Notice>}
    <div className="sms-entry">
      <Field label="短信验证码"><input autoFocus required value={code} inputMode="numeric" autoComplete="one-time-code"
        pattern="[0-9]{6}" maxLength={6} onChange={event => setCode(event.target.value.replace(/\D/g, ''))} /></Field>
      <button type="button" disabled={busy || seconds > 0} onClick={() => submit({kind: 'send_sms'})}>
        {seconds ? `${seconds} 秒后重发` : '重新发送'}
      </button>
    </div>
    <div className="verification-actions">
      <button className="primary" disabled={busy || code.length !== 6}>验证并继续登录</button>
    </div>
  </form>;
}

export function PasswordLogin({ instance, newLogin, onClose, onQr, refresh }: {
  instance: InstanceStatus; newLogin: boolean; onClose: () => void; onQr: () => void; refresh: () => Promise<void>;
}) {
  const [lastUin, setLastUin] = useState('');
  const [challenge, setChallenge] = useState<LoginChallenge | null>(null);
  const [readError, setReadError] = useState('');
  const [revision, setRevision] = useState(0);
  const operation = useOperation();
  const [editing, setEditing] = useState(newLogin);
  const tracking = instance.connected && !editing;
  const waiting = tracking && waitingForVerification(instance.state);
  useEffect(() => {
    setChallenge(null);
    setReadError('');
    if (!waiting) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      try {
        const result = await api.verification(instance.id, controller.signal);
        if (controller.signal.aborted) return;
        setReadError('');
        setChallenge(current => current?.id === result.challenge?.id ? current : result.challenge);
        timer = setTimeout(read, result.challenge ? 4000 : 800);
      } catch (error) {
        if (!controller.signal.aborted) setReadError(errorText(error));
      }
    }
    void read();
    return () => { controller.abort(); clearTimeout(timer); };
  }, [instance.id, instance.state, waiting, revision]);

  const submit = (answer: LoginAnswer) => {
    if (!challenge || operation.busy || Date.now() >= challenge.expiresAt) return;
    void operation.run(async () => {
      try {
        await api.verify(instance.id, challenge.id, answer);
        setChallenge(null);
        await refresh();
      } finally { setRevision(value => value + 1); }
    });
  };
  return <Modal title={`${instance.displayName} · ${waiting ? stateName(instance.state) : '密码登录'}`} onClose={onClose}>
    <div className="qq-login">
      {waiting ? <>
        {readError && <Notice kind="error">{readError} <button className="small" onClick={() => setRevision(value => value + 1)}>重试</button></Notice>}
        {challenge ? <VerificationForm key={challenge.id} challenge={challenge} submit={submit} busy={operation.busy} /> :
          !readError && <p role="status">正在获取验证信息…</p>}
      </> : tracking ? <p role="status">{stateName(instance.state)}，请稍候…</p> :
        <form autoComplete="off" onSubmit={event => {
          event.preventDefault();
          const form = event.currentTarget;
          const fields = new FormData(form);
          const uin = String(fields.get('uin')).trim();
          const password = String(fields.get('password'));
          (form.elements.namedItem('password') as HTMLInputElement).value = '';
          setLastUin(uin);
          setRevision(value => value + 1);
          void operation.run(async () => {
            await api.passwordLogin(instance.id, uin, password);
            await refresh();
            setEditing(false);
          });
        }}>
          {instance.connected && <p className="muted">提交后将结束当前登录任务，重新使用密码登录。</p>}
          <Field label="QQ 号" hint={instance.uin ? '此实例只能登录已绑定的 QQ 号。' : undefined}>
            <Input name="uin" autoFocus={!instance.uin && !lastUin} autoComplete="off" inputMode="numeric" pattern="[1-9][0-9]{3,9}" required maxLength={10} disabled={operation.busy}
              readOnly={!!instance.uin} defaultValue={instance.uin || lastUin} placeholder="输入要登录的 QQ 号" />
          </Field>
          <PasswordField key={revision} label="QQ 密码" hint="密码仅用于本次登录，成功后只保存登录票据。"
            name="password" required autoFocus={!!instance.uin || !!lastUin} autoComplete="off" disabled={operation.busy}
            spellCheck={false} maxLength={256} validate={value => passwordError(value, false)} placeholder="输入 QQ 密码" />
          {instance.error && !operation.busy && !operation.error && <Notice kind="error">{statusError(instance.error, instance.signingRejection)}</Notice>}
          <div className="form-actions">
            <button type="button" onClick={onClose}>取消</button>
            {instance.error && <button type="button" disabled={operation.busy} onClick={onQr}><QrCode size={16} />改用扫码登录</button>}
            <button className="primary" disabled={operation.busy}><KeyRound size={16} />{operation.busy ? '正在登录…' : '登录 QQ'}</button>
          </div>
        </form>}
      <Notice kind="error">{operation.error}</Notice>
      {tracking && <div className="form-actions">
        <button disabled={operation.busy} onClick={() => void operation.run(async () => {
          await api.command(instance.id, 'stop'); await refresh(); onClose();
        })}>取消登录</button>
        <button onClick={onClose}>关闭</button>
      </div>}
    </div>
  </Modal>;
}
