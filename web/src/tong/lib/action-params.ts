// Adapted from SnowLuma. Copyright (C) 2026 SnowLumaDevs. See web/licenses/SnowLuma-LICENSE.txt.
import type { DebugActionParam } from '@/tong/types';

function coerceParam({ name, type }: DebugActionParam, raw: string): unknown {
    if (raw === '') {
        return undefined;
    }

    if (/int|uint|number|messageId/i.test(type)) {
        const n = Number(raw);
        return Number.isFinite(n) && (!Number.isInteger(n) || Number.isSafeInteger(n)) ? n : raw;
    }

    if (type === 'bool' || type === 'boolean') {
        return raw === 'true' || raw === '1';
    }

    if (type === 'object' || type === 'string | object[]' || type.endsWith('[]') || type === 'array') {
        let parsed: unknown;

        try {
            parsed = JSON.parse(raw);
        } catch {
            throw new Error(`${name} 的 JSON 格式无效`);
        }

        const isObject = (value: unknown) =>
            typeof value === 'object' && value !== null && !Array.isArray(value);

        if (type === 'object' && !isObject(parsed)) {
            throw new Error(`${name} 必须是 JSON 对象`);
        }

        if (
            type === 'string | object[]' &&
            typeof parsed !== 'string' &&
            !(Array.isArray(parsed) && parsed.every(isObject))
        ) {
            throw new Error(`${name} 必须是 JSON 字符串或对象数组`);
        }

        if ((type.endsWith('[]') && type !== 'string | object[]' || type === 'array') && !Array.isArray(parsed)) throw new Error(`${name} 必须是 JSON 数组`);
        return parsed;
    }

    if (type === 'message') {
        const t = raw.trim();

        if ((t.startsWith('[') && t.endsWith(']')) || (t.startsWith('{') && t.endsWith('}'))) {
            try {
                return JSON.parse(t);
            } catch {
                /* fall through to literal */
            }
        }

        return raw;
    }

    return raw;
}

export function buildActionParams(
    params: DebugActionParam[],
    fields: Record<string, string>,
): Record<string, unknown> {
    const out: Record<string, unknown> = {};

    for (const param of params) {
        const raw = fields[param.name] ?? '';
        if (param.required && raw === '' && param.default === undefined) throw new Error(`${param.name} 为必填参数`);
        const value = raw === '' && param.default !== undefined ? param.default : coerceParam(param, raw);

        if (value !== undefined) {
            out[param.name] = value;
        }
    }

    return out;
}
