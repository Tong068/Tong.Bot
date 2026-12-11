// Bundle with the project's esbuild, then run with Node --expose-gc.
// No DOM rendering, EventSource connection or real account data is used.
import assert from 'node:assert/strict';
import { performance } from 'node:perf_hooks';
import { LOG_LIMIT, LiveStore } from '../src/stream';
import type { DiagnosticEvent } from '../src/types';

const incoming = 200;
const summaryBytes = 1024;
const fixture = (sequence: number, ids: boolean): DiagnosticEvent => ({
  sequence, time: '2026-12-05T00:00:00Z', kind: 'qq_log', data: {
    instanceId: 'fixture', kind: 'message', time: '2026-12-05T00:00:00Z',
    summary: `${sequence}:` + 'x'.repeat(summaryBytes),
    ...(ids ? { eventId: String(sequence), streamId: 'fixture' } : {}),
  },
});
const cases = [];
for (const ids of [false, true]) {
  const frames = Array.from({ length: LOG_LIMIT + incoming }, (_, n) => fixture(n + 1, ids));
  const samples = [];
  for (let round = 0; round < 6; round++) {
    const store = new LiveStore();
    for (const frame of frames.slice(0, LOG_LIMIT)) store.accept(frame);
    store.flush();
    (globalThis as typeof globalThis & { gc?: () => void }).gc?.();
    const stringify = JSON.stringify;
    let calls = 0;
    JSON.stringify = ((...args: Parameters<typeof JSON.stringify>) => { calls++; return stringify(...args); }) as typeof JSON.stringify;
    const start = performance.now();
    try {
      for (const frame of frames.slice(LOG_LIMIT)) { store.accept(frame); store.flush(); }
    } finally { JSON.stringify = stringify; }
    const elapsed_us = Math.round((performance.now() - start) * 1000);
    const state = store.snapshot();
    assert.equal(state.logs.length, LOG_LIMIT);
    assert.equal(state.droppedLogs, incoming);
    assert.equal(state.logs[0].summary, (frames[incoming].data as { summary: string }).summary);
    assert.equal(state.logs.at(-1)?.summary, (frames.at(-1)?.data as { summary: string }).summary);
    store.stop();
    if (round > 0) samples.push({ elapsed_us, key_serializations: calls });
  }
  const elapsed = samples.map(s => s.elapsed_us).sort((a, b) => a - b);
  cases.push({ ids, retained_logs: LOG_LIMIT, incoming, summary_bytes: summaryBytes,
    median_elapsed_us: elapsed[2], warmup_rounds: 1, measured_rounds: 5, samples });
}
console.log(JSON.stringify({ node: process.version, cases }, null, 2));
