import test from 'node:test';
import assert from 'node:assert/strict';
import { overviewTextReading } from '../src/overviewTextMetrics.ts';

test('overview extracts a single amount with its currency or unit', () => {
  assert.equal(overviewTextReading('¥7.13'), '¥7.13');
  assert.equal(overviewTextReading('$12.34 credits left'), '$12.34');
  assert.equal(overviewTextReading('¥0.00 — 余额耗尽 (open.bocha.cn)'), '¥0.00');
  assert.equal(overviewTextReading('剩余 10959 credits（套餐 1000；含额外额度） · 12-28 重置'), '10959 credits');
  assert.equal(overviewTextReading('1,200 points'), '1,200 points');
});

test('overview does not turn package descriptions, counts or ratios into a balance', () => {
  for (const value of ['Balance is available; team pool unknown', '¥100 of ¥200 used', '4/4 keys', '4 keys 月额度不限', '100%', '查询失败', '   ', null]) {
    assert.equal(overviewTextReading(value), null, value);
  }
});
