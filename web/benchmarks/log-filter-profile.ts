// 只测日志筛选，不包含 React 渲染及浏览器绘制。
import assert from 'node:assert/strict';
import { performance } from 'node:perf_hooks';
import { createLogSearch, filterLogs } from '../src/logFilter';
import { LOG_LIMIT } from '../src/stream';
import type { QqLog } from '../src/types';

const incoming = 100;
const logs: QqLog[] = Array.from({ length: LOG_LIMIT + incoming }, (_, i) => ({
  eventId: String(i), time: '2026-12-07T02:00:00Z', instanceId: 'one', account: 123,
  direction: 'in', kind: 'message', chatType: 'group', chatId: 123, chatName: 'fixture',
  senderId: 456, senderName: 'sender', summary: `${i}:${'X'.repeat(1024)}`,
  code: i % 2 ? 'REQUEST_TIMEOUT' : 'OK',
}));
const windows = Array.from({ length: incoming }, (_, i) => logs.slice(i + 1, i + 1 + LOG_LIMIT));
for (const query of ['', 'request_timeout']) {
  const samples = [];
  for (let round = 0; round < 6; round++) {
    globalThis.gc?.();
    const start = performance.now();
    const matches = createLogSearch(query);
    for (const items of windows) {
      const result = filterLogs(items, '', '', '', matches);
      assert.equal(result.length, query ? LOG_LIMIT / 2 : LOG_LIMIT);
      if (query) assert.equal(result[0].code, 'REQUEST_TIMEOUT');
    }
    const us = Math.round((performance.now() - start) * 1000);
    if (round) samples.push(us);
  }
  samples.sort((a, b) => a - b);
  console.log({ query, samples_us: samples, median_us: samples[2] });
}
