// Chat attachment state: validated files + pasted data URIs / image URLs.
// Pure React hook — no transport. Failures keep the already-accepted items
// and surface one error string so the composer can render it.

import { useCallback, useRef, useState } from 'react';
import {
  MAX_IMAGES,
  attachmentFromText,
  fileToAttachment,
} from './attachments.js';

export function useChatAttachments() {
  const [list, setList] = useState([]);
  const [error, setError] = useState('');
  // Readers may settle after a remove/clear; only append items whose drag
  // batch is still current.
  const generation = useRef(0);

  const addFiles = useCallback(async (files) => {
    const incoming = Array.from(files || []);
    if (!incoming.length) return;
    const gen = generation.current;
    setError('');
    const accepted = [];
    for (const file of incoming) {
      if (list.length + accepted.length >= MAX_IMAGES) {
        setError(`最多附带 ${MAX_IMAGES} 张图片`);
        break;
      }
      try {
        accepted.push(await fileToAttachment(file));
      } catch (e) {
        setError((e && e.message) || '图片读取失败');
      }
    }
    if (!accepted.length) return;
    if (gen !== generation.current) return;
    setList((current) => [...current, ...accepted].slice(0, MAX_IMAGES));
  }, [list.length]);

  /// Returns true when the pasted text was an image reference and got
  /// attached (the composer then prevents the text insertion).
  const addText = useCallback((text) => {
    const attachment = attachmentFromText(text);
    if (!attachment) return false;
    if (list.length >= MAX_IMAGES) {
      setError(`最多附带 ${MAX_IMAGES} 张图片`);
      return true;
    }
    setError('');
    setList((current) => [...current, attachment].slice(0, MAX_IMAGES));
    return true;
  }, [list.length]);

  const remove = useCallback((id) => {
    generation.current += 1;
    setList((current) => current.filter((item) => item.id !== id));
  }, []);

  const clear = useCallback(() => {
    generation.current += 1;
    setList([]);
    setError('');
  }, []);

  return { list, error, addFiles, addText, remove, clear };
}
