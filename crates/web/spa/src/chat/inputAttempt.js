import { newId } from '../fleet/model.js';
import { imageFingerprint } from '../ui/imageSrc.js';

// Keep the same id across a lost acknowledgement; reset only after success.
// The retry signature carries an image FINGERPRINT instead of the full
// base64 payload: a multi-MiB attachment would otherwise be stringified into
// every attempt key (and duplicated in memory). The POST body still carries
// the complete `images`.
export function prepareInput(previous, executionId, action, input, allocate = () => newId('input')) {
  const { images, ...rest } = input;
  const signature = JSON.stringify([executionId, action, rest, imageFingerprint(images)]);
  const attempt = previous?.signature === signature ? previous : { signature, id: allocate() };
  return { attempt, input: { ...input, input_id: attempt.id } };
}

export async function postSessionInput(post, reference, sessionId, input) {
  const prepared = prepareInput(reference.current, sessionId, input.delivery, input);
  reference.current = prepared.attempt;
  // A plain-text prompt keeps the pre-attachment payload shape: no `images`
  // key at all (the server defaults it to an empty list).
  const { images, ...rest } = prepared.input;
  const body = images?.length ? prepared.input : rest;
  const reply = await post(`/api/sessions/${encodeURIComponent(sessionId)}/prompt`, body);
  if (reply?.ok === false) throw new Error(reply.error || '输入被拒绝');
  if (reference.current === prepared.attempt) reference.current = null;
  return reply;
}
