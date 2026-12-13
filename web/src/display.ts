const stateNames: Record<string, string> = {
  online: '在线', offline: '离线', stopped: '已停止', logged_out: '已退出登录',
  starting: '启动中', connecting: '连接中', connected: '已连接', disconnected: '连接已断开',
  qr_pending: '等待扫码', waiting_scan: '等待扫码', waiting_confirm: '等待手机确认',
  logging_in: '登录中', restoring: '恢复登录态中', reconnecting: '重连中',
  'fetching-qr': '正在生成二维码', 'waiting-for-scan': '等待扫码', 'waiting-for-confirmation': '等待手机确认',
  'waiting-for-captcha': '等待人机验证', 'waiting-for-sms-request': '短信验证',
  'waiting-for-sms-action': '短信验证未完成',
  'waiting-for-uplink-sms': '发送短信验证',
  'waiting-for-verify-uin': '核对 QQ 号',
  'waiting-for-device-choice': '选择验证方式', 'waiting-for-phone': '手机 QQ 安全验证',
  'waiting-for-sms': '等待短信验证码', 'waiting-for-device': '等待设备验证',
  authenticating: '登录认证中', registering: '正在注册上线', 'registered-awaiting-heartbeat': '正在确认上线', 'online-verified': '在线',
  disabled: '未启用', waiting_login: '等待账号上线', listening: '监听中 · 可用', error: '运行异常', partial: '部分连接',
};
export function stateName(value: string) { return stateNames[value] ?? value; }
const directionNames: Record<string, string> = { system: '系统', in: '接收', out: '发送' };
const kindNames: Record<string, string> = { lifecycle: '生命周期', message: '消息' };
export function logDirectionName(value: string) { return directionNames[value] ?? value; }
export function logKindName(value: string) { return kindNames[value] ?? value; }
const categories: Record<string, string> = { system: '系统', account: '账号', login: '登录', message: '消息', signing: '签名', onebot: 'OneBot', http: 'HTTP', protocol: '协议' };
export function logCategoryName(value: string) { return categories[value] ?? logKindName(value); }
export function logLevelName(value: string) { return ({ TRACE: '追踪', DEBUG: '调试', INFO: '信息', WARN: '警告', ERROR: '错误' } as Record<string, string>)[value] ?? value; }

const clockFormat = new Intl.DateTimeFormat('zh-CN', { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false });
export function timeLabel(time: string | number) {
  const date = new Date(time);
  return Number.isNaN(date.getTime()) ? String(time) : clockFormat.format(date);
}
