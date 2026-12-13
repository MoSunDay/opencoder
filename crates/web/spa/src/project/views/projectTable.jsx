import { Button, DatePicker, Input, InputNumber, Select, Space, Table, Tooltip } from 'antd';
import { SearchOutlined } from '@ant-design/icons';
import { useState } from 'react';
import dayjs from 'dayjs';
import { useProjectView } from './viewState.jsx';
import { RowDragHandle, SortableRow, SortableRows } from '../sorting/rows.jsx';
import { tableLoading, tableRows } from '../../ui/tableLoading.js';

const EMPTY_FILTERS = Object.freeze({});
const EMPTY_EXTRA_FILTERS = Object.freeze([]);

export function hasFilterValue(column, value) {
  if (column?.kind === 'enum') return Array.isArray(value) && value.length > 0;
  if (column?.kind === 'number' || column?.kind === 'date') return Array.isArray(value) && (value[0] != null || value[1] != null);
  return String(value ?? '').trim().length > 0;
}

export function applyFilterValue(filters, column, value) {
  const next = { ...filters };
  if (column && hasFilterValue(column, value)) next[column.key] = value;
  else if (column) delete next[column.key];
  return next;
}

function Filter({ column, rows, value, onApply, onClear }) {
  const [draft, setDraft] = useState(value ?? (column.kind === 'enum' ? [] : column.kind === 'text' || !column.kind ? '' : [null, null]));
  const values = column.options || [...new Set(rows.flatMap((row) => {
    const value = column.searchValue(row); return Array.isArray(value) ? value : [value ?? '未关联'];
  }))].map((value) => ({ label: String(value), value }));
  return <div className="project-column-filter" onKeyDown={(event) => event.stopPropagation()}>
    {column.kind === 'enum' ? <Select aria-label={`搜索${column.title}`} mode="multiple" showSearch optionFilterProp="label" value={draft} onChange={setDraft} options={values} style={{ width: '100%' }} />
      : column.kind === 'number' ? <Space><InputNumber aria-label={`${column.title}最小值`} placeholder="最小值" value={draft?.[0]} onChange={(v) => setDraft([v, draft?.[1]])} /><InputNumber aria-label={`${column.title}最大值`} placeholder="最大值" value={draft?.[1]} onChange={(v) => setDraft([draft?.[0], v])} /></Space>
        : column.kind === 'date' ? <DatePicker.RangePicker aria-label={`搜索${column.title}`} value={draft?.map((v) => v ? dayjs(v) : null)} onChange={(v) => setDraft(v?.map((v) => v?.valueOf()) || [null, null])} />
          : <Input aria-label={`搜索${column.title}`} placeholder={`搜索${column.title}`} value={draft} onChange={(event) => setDraft(event.target.value)} onPressEnter={() => onApply(draft)} allowClear />}
    <Space style={{ marginTop: 10 }}><Button size="small" type="primary" onClick={() => onApply(draft)}>搜索</Button><Button size="small" onClick={onClear}>清除</Button></Space>
  </div>;
}
export function matchesColumn(column, row, filter) {
  const value = column.searchValue(row);
  if (column.kind === 'enum') return !filter?.length || (Array.isArray(value) ? value : [value ?? '未关联']).some((v) => filter.includes(v));
  if (column.kind === 'number' || column.kind === 'date') {
    if (!hasFilterValue(column, filter)) return true;
    if (value == null || value === '' || !Number.isFinite(Number(value))) return false;
    const numeric = Number(value);
    const min = filter[0] == null ? null : (column.kind === 'date' ? dayjs(filter[0]).startOf('day').valueOf() : filter[0]);
    const max = filter[1] == null ? null : (column.kind === 'date' ? dayjs(filter[1]).endOf('day').valueOf() : filter[1]);
    return (min == null || numeric >= min) && (max == null || numeric <= max);
  }
  return String(value ?? '').toLocaleLowerCase().includes(String(filter ?? '').trim().toLocaleLowerCase());
}
export function ProjectTable({
  columns, rows, label, onRowClick, pagination, viewKey, rowSorting,
  loading = false, defaultFilters = EMPTY_FILTERS, extraFilters = EMPTY_EXTRA_FILTERS,
  renderToolbar, renderToolbarEnd, filteredEmptyText, locale, ...rest
}) {
  const [view, setView] = useProjectView(`table:${viewKey || label}`, { filters: defaultFilters, page: 1 });
  const { filters, page } = view;
  const filterDefs = extraFilters.length ? [...columns, ...extraFilters] : columns;
  const setPage = (page) => setView((current) => ({ ...current, page }));
  const setFilter = (key, value) => {
    const column = filterDefs.find((item) => item.key === key);
    if (!column) return;
    setView((current) => ({ ...current, filters: applyFilterValue(current.filters, column, value), page: 1 }));
  };
  const clearFilters = () => setView((current) => ({ ...current, filters: {}, page: 1 }));
  const shown = rows.filter((row) => filterDefs.every((column) => !Object.prototype.hasOwnProperty.call(filters, column.key) || matchesColumn(column, row, filters[column.key])));
  const active = filterDefs.some((column) => Object.prototype.hasOwnProperty.call(filters, column.key) && hasFilterValue(column, filters[column.key]));
  const mapped = columns.map(({ kind, searchValue, options, ...column }) => searchValue ? {
    ...column,
    filteredValue: Object.prototype.hasOwnProperty.call(filters, column.key) && hasFilterValue({ kind }, filters[column.key]) ? [filters[column.key]] : null,
    filterIcon: <SearchOutlined aria-label={`筛选${column.title}`} />,
    filterDropdown: ({ close }) => <Filter key={JSON.stringify(filters[column.key])} column={{ ...column, kind, searchValue, options }} rows={rows} value={filters[column.key]}
      onApply={(value) => { setView((current) => ({ ...current, filters: applyFilterValue(current.filters, { ...column, kind }, value), page: 1 })); close(); }}
      onClear={() => { setView((current) => { const next = { ...current.filters }; delete next[column.key]; return { ...current, filters: next, page: 1 }; }); close(); }} />,
  } : column);
  const displayedColumns = rowSorting ? [{ key: 'drag', width: 44, fixed: 'left', render: (_, row) => <RowDragHandle title={row.title} /> }, ...mapped] : mapped;
  const effectiveLocale = active && rows.length > 0 && shown.length === 0 && filteredEmptyText
    ? { ...locale, emptyText: filteredEmptyText }
    : locale;
  const table = <Table {...rest} locale={effectiveLocale} rowKey="id" tableLayout="fixed" size="small" columns={displayedColumns} dataSource={tableRows(loading, shown)} loading={tableLoading(loading)}
      components={rowSorting ? { body: { row: SortableRow } } : undefined}
      pagination={pagination === false ? false : { current: page, pageSize: 20, showSizeChanger: false, onChange: setPage, hideOnSinglePage: true }}
      onRow={(row) => ({ onClick: () => onRowClick?.(row), className: onRowClick ? 'project-table-row' : '' })} />;
  const toolbarApi = { filters, setFilter, clearFilters, active };
  const toolbar = renderToolbar ? renderToolbar(toolbarApi) : null;
  const toolbarEnd = renderToolbarEnd ? renderToolbarEnd(toolbarApi) : null;
  return <div className="project-table" aria-label={label}>
    {(toolbar || toolbarEnd || active) && (
      <div className="project-table-toolbar">
        {toolbar}
        {active && <Button size="small" onClick={clearFilters}>清除全部列筛选</Button>}
        {toolbarEnd && <div className="project-table-toolbar-end">{toolbarEnd}</div>}
      </div>
    )}
    {rowSorting ? <SortableRows rows={shown} {...rowSorting}>{table}</SortableRows> : table}
  </div>;
}
export function TableText({ children }) { return <Tooltip title={children}><span className="project-table-text">{children || '未关联'}</span></Tooltip>; }
export const dateColumn = { title: '更新时间', key: 'updated', width: '15%', kind: 'date', searchValue: (row) => row.updated_at, render: (_, row) => <TableText>{dayjs(row.updated_at).format('YYYY-MM-DD HH:mm')}</TableText> };
