import type { ActionDescriptor } from '@/types';
import type { DebugActionDoc, DebugActionParam } from '../types';
export function debugDoc(action: ActionDescriptor): DebugActionDoc {
  return {
    name: action.action, aliases: action.aliases ?? [], summary: action.description,
    category: action.category ?? '其他', readOnly: action.readOnly ?? /^(get_|fetch_|can_|check_)/.test(action.action), stream: action.stream,
    returns: action.returnsDescription ?? (typeof action.returns === 'string' ? action.returns : undefined),
    invariants: action.invariants, coverage: action.coverage, reason: action.reason, returnsSchema: action.returns,
    examples: action.examples?.length ? action.examples : [{ summary: '请求示例', params: action.example.params as Record<string, unknown> }],
    params: Object.entries(action.parameters).map(([name, raw]) => {
      const value = typeof raw === 'object' && raw ? raw as Record<string, unknown> : { type: String(raw) };
      const schema = value.schema as Record<string, unknown> | undefined;
      return { name, type: String(value.type ?? 'string'), required: value.required === true,
        default: value.default, desc: String(value.description ?? value.desc ?? schema?.description ?? ''),
        role: value.role as DebugActionParam['role'], values: (value.values ?? schema?.enum) as DebugActionParam['values'] };
    }),
  };
}
