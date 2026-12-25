import { useEffect, useState } from 'react';
import { Image as ImageIcon, ZoomIn, ZoomOut } from 'lucide-react';
import { coreClient } from '../lib/coreClient';

interface ImageViewerProps {
  path: string;
}

export function ImageViewer({ path }: ImageViewerProps) {
  const [url, setUrl] = useState<string | null>(null);
  const [mimeType, setMimeType] = useState<string | null>(null);
  const [dimensions, setDimensions] = useState<{ w: number; h: number } | null>(null);
  const [zoom, setZoom] = useState(1);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setUrl(null);
    setMimeType(null);
    setDimensions(null);
    setZoom(1);
    setError(null);

    void coreClient
      .getAssetBlobUrl(path)
      .then((res) => {
        if (cancelled) return;
        setUrl(res.url);
        setMimeType(res.mimeType);
      })
      .catch((err) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : '图片加载失败');
      });

    return () => {
      cancelled = true;
    };
  }, [path]);

  const title = path.split('/').pop() ?? path;

  return (
    <div className="knote-image-viewer" data-testid="image-viewer">
      <div className="knote-pdf-toolbar">
        <div className="knote-pdf-title">
          <ImageIcon size={15} style={{ color: 'var(--accent)', flexShrink: 0 }} />
          <span className="knote-ellipsis">{title}</span>
          {dimensions && (
            <span className="knote-pill">
              {dimensions.w}×{dimensions.h}
            </span>
          )}
          {mimeType && (
            <span className="knote-pill">{mimeType.replace('image/', '').toUpperCase()}</span>
          )}
        </div>

        <div className="knote-pdf-controls">
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="缩小"
            onClick={() => setZoom((z) => Math.max(0.25, Number((z - 0.25).toFixed(2))))}
          >
            <ZoomOut size={15} />
          </button>
          <span className="knote-pill">{Math.round(zoom * 100)}%</span>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="放大"
            onClick={() => setZoom((z) => Math.min(4, Number((z + 0.25).toFixed(2))))}
          >
            <ZoomIn size={15} />
          </button>
        </div>
      </div>

      <div className="knote-image-stage">
        {error ? (
          <div className="knote-pdf-state knote-pdf-error">{error}</div>
        ) : !url ? (
          <div className="knote-pdf-state">正在加载图片…</div>
        ) : (
          <div className="knote-image-frame">
            <img
              src={url}
              alt={title}
              className="knote-image-viewer-img"
              style={{ transform: zoom === 1 ? undefined : `scale(${zoom})`, transformOrigin: 'center center' }}
              onLoad={(e) => {
                const img = e.currentTarget;
                if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                  setDimensions({ w: img.naturalWidth, h: img.naturalHeight });
                }
              }}
            />
          </div>
        )}
      </div>
    </div>
  );
}
