import { describe, expect, it, vi } from 'vitest';
import { prepareInput, postSessionInput } from './inputAttempt.js';

describe('shared execution input ids', () => {
  it('retries the same message once and separates new messages and sessions', () => {
    const first = prepareInput(null, 'agent-1', 'steer', { prompt: 'continue' }, () => 'first');
    const retry = prepareInput(first.attempt, 'agent-1', 'steer', { prompt: 'continue' }, () => 'unwanted');
    expect(retry.input.input_id).toBe('first');
    expect(prepareInput(first.attempt, 'agent-2', 'steer', { prompt: 'continue' }, () => 'second').input.input_id).toBe('second');
    expect(prepareInput(null, 'agent-1', 'steer', { prompt: 'continue' }, () => 'next').input.input_id).toBe('next');
  });
});

it('retains a lost input acknowledgement and clears only the successful attempt', async () => {
  const ref = { current: null };
  const post = vi.fn().mockRejectedValueOnce(new Error('lost reply')).mockResolvedValue({ ok: true });
  const input = { prompt: 'continue', delivery: 'steer' };
  await expect(postSessionInput(post, ref, 'agent-1', input)).rejects.toThrow('lost reply');
  const pending = ref.current;
  await postSessionInput(post, ref, 'agent-1', input);
  expect(post.mock.calls[0]).toEqual(post.mock.calls[1]);
  expect(post.mock.calls[1][1].input_id).toBe(pending.id);
  expect(ref.current).toBeNull();
});

it('fingerprints images for the retry signature but posts the full payload', async () => {
  const ref = { current: null };
  const post = vi.fn().mockRejectedValueOnce(new Error('lost reply')).mockResolvedValue({ ok: true });
  const image = 'data:image/png;base64,' + 'A'.repeat(5000);
  const input = { prompt: '', delivery: 'steer', images: [image] };
  await expect(postSessionInput(post, ref, 's1', input)).rejects.toThrow('lost reply');
  expect(JSON.stringify(ref.current.signature)).not.toContain(image);
  expect(ref.current.signature.length).toBeLessThan(500);
  await postSessionInput(post, ref, 's1', input);
  expect(post.mock.calls[1][1]).toMatchObject({ images: [image], input_id: ref.current?.id ?? expect.any(String) });
  expect(post.mock.calls[0][1].input_id).toBe(post.mock.calls[1][1].input_id);
  expect(ref.current).toBeNull();
});

it('allocates a new id when the image payload changes', () => {
  const first = prepareInput(null, 's1', 'steer', { prompt: '', images: ['data:image/png;base64,AAAA'] }, () => 'a');
  const changed = prepareInput(first.attempt, 's1', 'steer', { prompt: '', images: ['data:image/png;base64,AABB'] }, () => 'b');
  expect(changed.input.input_id).toBe('b');
  const same = prepareInput(first.attempt, 's1', 'steer', { prompt: '', images: ['data:image/png;base64,AAAA'] }, () => 'c');
  expect(same.input.input_id).toBe('a');
});

it('omits the images key for a plain-text prompt', async () => {
  const post = vi.fn().mockResolvedValue({ ok: true });
  await postSessionInput(post, { current: null }, 's1', { prompt: 'hi', delivery: 'steer', images: [] });
  expect(post.mock.calls[0][1]).toEqual({ prompt: 'hi', delivery: 'steer', input_id: expect.any(String) });
});
