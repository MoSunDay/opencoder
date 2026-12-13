import { expect, it } from 'vitest';
import dayjs from 'dayjs';
import { applyFilterValue, hasFilterValue, matchesColumn } from '../views/projectTable.jsx';

it('filters text, multiple tags, inclusive numeric ranges and complete date days', () => {
  const text = { searchValue: (r) => r.title };
  expect(matchesColumn(text, { title: 'Release API' }, ' api ')).toBe(true);
  expect(matchesColumn(text, { title: 'Release API' }, 'web')).toBe(false);
  const tags = { kind: 'enum', searchValue: (r) => r.tags };
  expect(matchesColumn(tags, { tags: ['前端', '重点'] }, ['重点'])).toBe(true);
  expect(matchesColumn(tags, { tags: [] }, ['重点'])).toBe(false);
  const number = { kind: 'number', searchValue: (r) => r.progress };
  expect(matchesColumn(number, { progress: 50 }, [50, 100])).toBe(true);
  expect(matchesColumn(number, { progress: 49 }, [50, null])).toBe(false);
  expect(matchesColumn(number, { progress: null }, [null, 100])).toBe(false);
  const date = { kind: 'date', searchValue: (r) => r.updated };
  const dayStart = dayjs('2026-09-30T14:30:00').valueOf();
  const dayEnd = dayjs('2026-09-30T09:15:00').valueOf();
  expect(matchesColumn(date, { updated: dayjs('2026-09-30T00:00:00').valueOf() }, [dayStart, dayEnd])).toBe(true);
  expect(matchesColumn(date, { updated: dayjs('2026-09-30T23:59:59').valueOf() }, [dayStart, dayEnd])).toBe(true);
  expect(matchesColumn(date, { updated: dayjs('2026-09-29T23:59:59').valueOf() }, [dayStart, dayEnd])).toBe(false);
  expect(matchesColumn(date, { updated: dayjs('2026-10-01T00:00:00').valueOf() }, [dayStart, dayEnd])).toBe(false);
  expect(matchesColumn(date, { updated: null }, [dayStart, dayEnd])).toBe(false);
  expect(matchesColumn(date, { updated: null }, [null, null])).toBe(true);
});

it('detects empty filter values and removes cleared keys immutably', () => {
  const status = { key: 'status', kind: 'enum' };
  const title = { key: 'title' };
  const count = { key: 'count', kind: 'number' };
  const created = { key: 'created', kind: 'date' };

  expect(hasFilterValue(status, ['进行中'])).toBe(true);
  expect(hasFilterValue(status, [])).toBe(false);
  expect(hasFilterValue(title, '  ')).toBe(false);
  expect(hasFilterValue(title, 'abc')).toBe(true);
  expect(hasFilterValue(count, [null, null])).toBe(false);
  expect(hasFilterValue(count, [1, null])).toBe(true);
  expect(hasFilterValue(created, [null, null])).toBe(false);
  expect(hasFilterValue(created, [1000, 2000])).toBe(true);

  const initial = { status: ['进行中'], title: '甲', created: [1000, 2000] };
  const clearedStatus = applyFilterValue(initial, status, []);
  expect(clearedStatus).toEqual({ title: '甲', created: [1000, 2000] });
  expect(initial).toEqual({ status: ['进行中'], title: '甲', created: [1000, 2000] });
  expect(applyFilterValue(clearedStatus, created, [null, null])).toEqual({ title: '甲' });
  expect(applyFilterValue(clearedStatus, status, ['已归档'])).toEqual({ title: '甲', created: [1000, 2000], status: ['已归档'] });
});
