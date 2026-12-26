import { describe, expect, it } from 'vitest';
import {
  buildEnvSwitchPatch,
  buildModeConfigPatch,
  configEndpoint,
  extractModeForm,
} from './configEnvModel.js';

describe('configEnvModel pure helpers', () => {
  it('extracts Act/Plan form defaults and shared hints without mutating config', () => {
    const cfg = {
      modes: {
        shared: { reasoning_effort: 'medium', max_tokens: 4096, context_limit: 200000 },
        act: { reasoning_effort: 'high', interleaved_thinking: true, max_tokens: 8192, cache_salt: false, multimodal: true, ultra: true },
      },
    };
    const act = extractModeForm(cfg, 'act');
    expect(act).toMatchObject({
      reasoning_effort: 'high',
      interleaved_thinking: 'true',
      max_tokens: '8192',
      context_limit: '',
      cache_salt: 'false',
      multimodal: 'true',
      ultra: 'true',
    });
    const plan = extractModeForm(cfg, 'plan');
    expect(plan).toMatchObject({
      reasoning_effort: '__inherit__',
      interleaved_thinking: '__inherit__',
      max_tokens: '',
      context_limit: '',
      cache_salt: '__inherit__',
      multimodal: '__inherit__',
      ultra: '__inherit__',
    });
  });

  it('builds valid Act/Plan patches without project.env and rejects invalid numbers', () => {
    const ok = buildModeConfigPatch('plan', {
      reasoning_effort: 'low',
      interleaved_thinking: 'false',
      max_tokens: '4096',
      context_limit: '',
      cache_salt: 'true',
      multimodal: 'true',
      ultra: 'false',
    });
    expect(ok).toEqual({
      patch: {
        modes: {
          plan: {
            reasoning_effort: 'low',
            interleaved_thinking: false,
            max_tokens: 4096,
            context_limit: null,
            cache_salt: true,
            multimodal: true,
            ultra: false,
          },
        },
      },
    });
    expect(ok.patch.project).toBeUndefined();

    expect(buildModeConfigPatch('act', { max_tokens: 'abc' }).error).toContain('max_tokens');
    expect(buildModeConfigPatch('act', { context_limit: '0' }).error).toContain('context_limit');
  });

  it('always binds Env mutations to scope=repo and formats node/scope query paths', () => {
    expect(buildEnvSwitchPatch('select', 'staging')).toEqual({
      scope: 'repo',
      patch: { project: { env: 'staging' } },
    });
    expect(buildEnvSwitchPatch('select', '  ').error).toBeTruthy();
    expect(buildEnvSwitchPatch('disable')).toEqual({ scope: 'repo', patch: { project: { env: '' } } });
    expect(buildEnvSwitchPatch('clear')).toEqual({ scope: 'repo', patch: { project: { env: null } } });

    expect(configEndpoint('/api/config', 'node-a', 'global')).toBe('/api/config?node_id=node-a&scope=global');
    expect(configEndpoint('/api/config/envs', 'node-a')).toBe('/api/config/envs?node_id=node-a');
    expect(configEndpoint('/api/config')).toBe('/api/config');
  });
});
