import http from 'k6/http';
import { check } from 'k6';

export const options = {
  scenarios: { paced: {
    executor: 'constant-arrival-rate', rate: Number(__ENV.PROBE_RATE), timeUnit: '1s',
    duration: '6s', preAllocatedVUs: 16, maxVUs: 16, gracefulStop: '1s',
  } },
  summaryTrendStats: ['med', 'p(99)', 'max'],
};

export default function () {
  if (__ENV.PROBE_BURN === '1') {
    const deadline = Date.now() + 10;
    while (Date.now() < deadline) {} // Plant client work before network dispatch.
  }
  check(http.get(__ENV.PROBE_URL), { reply: (r) => r.status === 200 && r.body === 'ok' });
}
