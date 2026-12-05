// modelNotice.test.js — appliedNotice maps the runner's applied receipt
// frames to notice payloads: a model pick → ok/err toast, a config reload →
// err only (a clean reload stays silent), everything else → null.

import { describe, expect, it } from 'vitest';
import { appliedNotice } from './chat/modelNotice.js';

describe('appliedNotice', () => {
  it('a model pick that applied reads as a success notice naming the model', () => {
    expect(appliedNotice({ event: 'model_override_applied', data: { mode: 'act', model: 'm2', error: null } }))
      .toEqual({ type: 'success', text: '模型已生效: m2' });
    // A missing model still reports the applied pick (empty id, never a throw).
    expect(appliedNotice({ event: 'model_override_applied', data: { mode: 'act' } }))
      .toEqual({ type: 'success', text: '模型已生效: ' });
  });

  it('a refused model pick reads as an error notice carrying the reason', () => {
    expect(appliedNotice({ event: 'model_override_applied', data: { mode: 'act', model: 'm2', error: 'unknown model' } }))
      .toEqual({ type: 'error', text: '模型应用失败: unknown model' });
  });

  it('a refused config reload reads as an error notice', () => {
    expect(appliedNotice({ event: 'config_reload_applied', data: { error: 'bad toml' } }))
      .toEqual({ type: 'error', text: '配置应用失败: bad toml' });
  });

  it('a clean config reload stays silent', () => {
    expect(appliedNotice({ event: 'config_reload_applied', data: { error: null } })).toBeNull();
    expect(appliedNotice({ event: 'config_reload_applied', data: {} })).toBeNull();
    expect(appliedNotice({ event: 'config_reload_applied' })).toBeNull();
  });

  it('unrelated frames and garbage map to null', () => {
    expect(appliedNotice({ event: 'model_switched', data: { model: 'm2' } })).toBeNull();
    expect(appliedNotice({ event: 'queue_consumed', data: {} })).toBeNull();
    expect(appliedNotice({ event: 'text_delta', data: 'not an object' })).toBeNull();
    expect(appliedNotice({})).toBeNull();
    expect(appliedNotice(null)).toBeNull();
    expect(appliedNotice(undefined)).toBeNull();
    expect(appliedNotice('model_override_applied')).toBeNull();
    expect(appliedNotice(42)).toBeNull();
  });
});
