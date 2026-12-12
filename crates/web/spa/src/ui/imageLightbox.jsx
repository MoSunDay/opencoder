// ui/imageLightbox.jsx — 全屏图片大图预览浮层（支持双指/按钮缩放与一键关闭，纯函数无 class）。
import { useEffect, useRef, useState } from 'react';
import { Button } from 'antd';
import { CloseOutlined, ZoomInOutlined, ZoomOutOutlined } from '@ant-design/icons';
import { safeImageSrc } from './imageSrc.js';

const MIN_SCALE = 1;
const MAX_SCALE = 4;

function clampScale(value) {
  return Math.max(MIN_SCALE, Math.min(MAX_SCALE, Math.round(value * 100) / 100));
}

function touchDistance(touches) {
  if (!touches || touches.length < 2) return 0;
  const dx = touches[0].clientX - touches[1].clientX;
  const dy = touches[0].clientY - touches[1].clientY;
  return Math.hypot(dx, dy);
}

export function ImageLightbox({ open, src, alt = '图片预览', onClose }) {
  const [scale, setScale] = useState(1);
  const pinchRef = useRef(null);
  const safeSrc = safeImageSrc(src);

  useEffect(() => {
    if (!open) return undefined;
    setScale(1);
    const onKey = (e) => {
      if (e.key === 'Escape') onClose?.();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, src, onClose]);

  if (!open || !safeSrc) return null;

  const zoomIn = () => setScale((s) => clampScale(s + 0.5));
  const zoomOut = () => setScale((s) => clampScale(s - 0.5));
  const resetZoom = () => setScale(1);

  const onTouchStart = (e) => {
    if (e.touches && e.touches.length === 2) {
      pinchRef.current = { dist: touchDistance(e.touches), startScale: scale };
    }
  };

  const onTouchMove = (e) => {
    if (pinchRef.current && e.touches && e.touches.length === 2) {
      const dist = touchDistance(e.touches);
      if (pinchRef.current.dist > 0 && dist > 0) {
        setScale(clampScale(pinchRef.current.startScale * (dist / pinchRef.current.dist)));
      }
    }
  };

  const onTouchEnd = () => {
    pinchRef.current = null;
  };

  return (
    <div
      className="oc-image-lightbox"
      role="dialog"
      aria-modal="true"
      aria-label="图片大图预览"
      onClick={(e) => { if (e.target === e.currentTarget) onClose?.(); }}
    >
      <div className="oc-image-lightbox-bar">
        <Button
          size="small"
          aria-label="缩小图片"
          icon={<ZoomOutOutlined aria-hidden />}
          disabled={scale <= MIN_SCALE}
          onClick={zoomOut}
        />
        <Button size="small" aria-label="重置缩放" onClick={resetZoom}>
          {Math.round(scale * 100)}%
        </Button>
        <Button
          size="small"
          aria-label="放大图片"
          icon={<ZoomInOutlined aria-hidden />}
          disabled={scale >= MAX_SCALE}
          onClick={zoomIn}
        />
        <Button
          size="small"
          aria-label="关闭图片预览"
          icon={<CloseOutlined aria-hidden />}
          onClick={onClose}
        >
          关闭
        </Button>
      </div>
      <div
        className="oc-image-lightbox-stage"
        onTouchStart={onTouchStart}
        onTouchMove={onTouchMove}
        onTouchEnd={onTouchEnd}
        onClick={(e) => { if (e.target === e.currentTarget) onClose?.(); }}
      >
        <img
          src={safeSrc}
          alt={alt}
          className="oc-image-lightbox-img"
          style={{ transform: `scale(${scale})` }}
          onDoubleClick={() => setScale((s) => (s > 1 ? 1 : 2))}
        />
      </div>
    </div>
  );
}
