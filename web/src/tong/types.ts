// SnowLuma debug contracts; Tong.Bot adapter extensions below.
export interface QQInfo { uin: string; nickname: string; avatar?: string }
export type FieldRole =
    | 'group_id'
    | 'user_id'
    | 'member_id'
    | 'message_id'
    | 'file_id'
    | 'file'
    | 'image'
    | 'record'
    | 'video'
    | 'duration'
    | 'timestamp'
    | 'face_id';

export interface DebugActionParam {
    name: string;
    type: string;
    required: boolean;
    default?: unknown;
    desc?: string;
    values?: (string | number)[];
    /** Semantic role (group_id / user_id / image / …) for widget selection. */
    role?: FieldRole;
}
export interface DebugActionDoc {
    coverage?: string; reason?: string; returnsSchema?: unknown;
    examples?: { summary?: string; notes?: string; params?: Record<string, unknown> }[];
    name: string;
    aliases: string[];
    category?: string;
    summary?: string;
    returns?: string;
    readOnly: boolean;
    /** True for Stream API actions — invoke via the streaming transport. */
    stream?: boolean;
    /** Cross-field constraints, for display in the tester / API browser. */
    invariants?: string[];
    params: DebugActionParam[];
}

/** One frame relayed from /api/debug/invoke-stream — an OB11 envelope carrying
 *  the stream marker. Intermediate frames have `data.type` of stream/error;
 *  the terminal frame mirrors the action's final response. */
export interface DebugStreamFrame {
    status: string;
    retcode?: number;
    data?: unknown;
    message?: string;
    wording?: string;
    stream?: string;
    echo?: unknown;
}

/** Result of POST /api/debug/upload — a path on the SERVER for a send action. */
export interface DebugUploadResult {
    status: string;
    path?: string;
    size?: number;
    message?: string;
}
export interface DebugInvokeResult {
    status: string;
    retcode?: number;
    data?: unknown;
    message?: string;
    wording?: string;
}
export type DebugStreamMessage =
    | { kind: 'ready' }
    | { kind: 'dropped'; count: number }
    | { kind: 'event'; uin: string; event: Record<string, unknown> }
    | {
          kind: 'action';
          uin: string;
          action: string;
          params: Record<string, unknown>;
          response: Record<string, unknown>;
          ms: number;
      };

