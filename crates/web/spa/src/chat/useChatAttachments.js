// Chat attachment state: validated files + client-side adaptive compression +
// pasted data URIs / image URLs. Pure React hook — no transport.
import { useCallback, useRef, useState } from 'react';
import {
  MAX_IMAGES,
  attachmentFromText,
  fileToAttachment,
} from './attachments.js';

export function useChatAttachments() {
  const [list, setList] = useState([]);
  const [error, setError] = useState('');
  const [hint, setHint] = useState('');
  const [processing, setProcessing] = useState(false);
  const generation = useRef(0);

  const addFiles = useCallback(async (files) => {
    const incoming = Array.from(files || []);
    if (!incoming.length) return;
    const gen = generation.current;
    setError('');
    setHint('');
    setProcessing(true);
    const accepted = [];
    const notices = [];
    try {
      for (const file of incoming) {
        if (list.length + accepted.length >= MAX_IMAGES) {
          setError(`最多附带 ${MAX_IMAGES} 张图片`);
          break;
        }
        try {
          const item = await fileToAttachment(file);
          accepted.push(item);
          if (item.compressionNotice) notices.push(item.compressionNotice);
        } catch (e) {
          setError((e && e.message) || '图片读取失败');
        }
      }
      if (gen !== generation.current) return;
      if (notices.length) setHint(notices[notices.length - 1]);
      if (!accepted.length) return;
      setList((current) => [...current, ...accepted].slice(0, MAX_IMAGES));
    } finally {
      if (gen === generation.current) setProcessing(false);
    }
  }, [list.length]);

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
    setProcessing(false);
    setList((current) => current.filter((item) => item.id !== id));
  }, []);

  const clear = useCallback(() => {
    generation.current += 1;
    setProcessing(false);
    setList([]);
    setError('');
    setHint('');
  }, []);

  return { list, error, hint, processing, addFiles, addText, remove, clear };
}
