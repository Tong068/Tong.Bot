// Debug UI ported from SnowLuma; backend contracts are adapted in tong/lib/api.tsx.
import { useMemo, useState } from 'react';
import { MotionConfig } from 'motion/react';
import { BookOpen, Bug, FlaskConical, MessageSquarePlus, RadioTower } from 'lucide-react';
import { api } from './api';
import { Notice } from './ui';
import { useResource } from './workspaceData';
import type { InstanceStatus } from './types';
import { Tabs } from './tong/components/ui/tabs';
import { ActionTester } from './tong/components/debug/action-tester';
import { MessageComposer } from './tong/components/debug/message-composer';
import { LiveActivity } from './tong/components/debug/live-activity';
import { ApiBrowser } from './tong/components/debug/api-browser';
import { TaskBadge } from './tong/components/debug/task-badge';
import { DebugApiProvider } from './tong/lib/api';
import { DebugTaskProvider } from './tong/contexts/DebugTaskContext';
import { debugDoc } from './tong/lib/catalog';
import './debug.css';

type Tab = 'tester' | 'compose' | 'activity' | 'api';
export function Debug({ instances }: { instances: InstanceStatus[] }) {
  return <MotionConfig reducedMotion="user"><DebugApiProvider instances={instances}><DebugTaskProvider><Workbench instances={instances} /></DebugTaskProvider></DebugApiProvider></MotionConfig>;
}
function Workbench({ instances }: { instances: InstanceStatus[] }) {
  const catalog = useResource(api.catalog, true, 0); const docs = useMemo(() => (catalog.data ?? []).map(debugDoc), [catalog.data]);
  const [tab, setTab] = useState<Tab>('tester'); const [account, setAccount] = useState('');
  const [composerVisited, setComposerVisited] = useState(false);
  const changeTab = (next: Tab) => { if (next === 'compose') setComposerVisited(true); setTab(next); };
  const [preset, setPreset] = useState<{ name: string; nonce: number }>();
  const accounts = useMemo(() => instances.map(item => ({ uin: item.id, nickname: `${item.displayName}${item.uin ? ` · ${item.uin}` : ' · 未登录'}` })), [instances]);
  const uin = accounts.some(item => item.uin === account) ? account : accounts[0]?.uin ?? '';
  return <div className="tong-debug mx-auto flex max-w-6xl flex-col gap-6">
    <header className="sticky top-0 z-30 -mx-1 flex flex-col gap-3 rounded-b-2xl bg-background/60 px-1 py-3 backdrop-blur-xl">
      <div className="flex items-center gap-3"><div className="flex h-10 w-10 items-center justify-center rounded-2xl bg-primary/10 text-primary"><Bug className="h-5 w-5" /></div><div><h1 id="page-title" tabIndex={-1} className="text-2xl font-semibold tracking-tight">开发者工具</h1><p className="text-sm text-muted-foreground">接口测试 · 消息构建 · 实时观测 · API 参考</p></div></div>
      <Tabs aria-label="调试工具" value={tab} onChange={changeTab} items={[
        { value: 'tester', label: '测试台', icon: <FlaskConical className="h-4 w-4" /> },
        { value: 'compose', label: '消息构建', icon: <MessageSquarePlus className="h-4 w-4" /> },
        { value: 'activity', label: '实时活动', icon: <RadioTower className="h-4 w-4" /> },
        { value: 'api', label: 'API 浏览器', icon: <BookOpen className="h-4 w-4" />, badge: docs.length || undefined },
      ]} />
    </header>
    <Notice kind="error">{catalog.error && <>{catalog.error} <button onClick={() => void catalog.refresh()}>重新读取目录</button></>}</Notice>
    {catalog.loading && !catalog.data && <p role="status">正在读取接口目录…</p>}
    {!accounts.length && <Notice>还没有可调试的账号。<a href="#accounts">先添加账号</a>。</Notice>}
    <div role="tabpanel" aria-label="测试台" hidden={tab !== 'tester'}><ActionTester accounts={accounts} docs={docs} presetAction={preset} uin={uin} onUinChange={setAccount} redPacketsAvailable /></div>
    <div role="tabpanel" aria-label="消息构建" hidden={tab !== 'compose'}>{composerVisited && <MessageComposer accounts={accounts} />}</div>
    <div role="tabpanel" aria-label="实时活动" hidden={tab !== 'activity'}><LiveActivity active={tab === 'activity'} redPacketsAvailable /></div>
    {tab === 'api' && <div role="tabpanel" aria-label="API 浏览器"><ApiBrowser docs={docs} onTry={name => { setPreset(value => ({ name, nonce: (value?.nonce ?? 0) + 1 })); setTab('tester'); }} /></div>}
    <TaskBadge />
  </div>;
}
