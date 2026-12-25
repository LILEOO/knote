import { useEffect, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, FileType, ZoomIn, ZoomOut } from 'lucide-react';
import * as pdfjsLib from 'pdfjs-dist';
import pdfWorkerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url';
import { coreClient } from '../lib/coreClient';

pdfjsLib.GlobalWorkerOptions.workerSrc = pdfWorkerUrl;

interface PdfViewerProps {
  path: string;
}

export function PdfViewer({ path }: PdfViewerProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const docRef = useRef<pdfjsLib.PDFDocumentProxy | null>(null);
  const taskRef = useRef<pdfjsLib.PDFDocumentLoadingTask | null>(null);
  const [pageNum, setPageNum] = useState(1);
  const [numPages, setNumPages] = useState(0);
  const [scale, setScale] = useState(1.25);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    setPageNum(1);
    setNumPages(0);

    const loadDoc = async () => {
      try {
        const asset = await coreClient.readAssetBytes(path);
        if (cancelled) return;
        const task = pdfjsLib.getDocument({ data: asset.bytes });
        taskRef.current = task;
        const pdfDoc = await task.promise;
        if (cancelled) {
          await task.destroy();
          return;
        }
        docRef.current = pdfDoc;
        setNumPages(pdfDoc.numPages);
        setLoading(false);
      } catch (err) {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : 'PDF 加载失败');
        setLoading(false);
      }
    };

    void loadDoc();
    return () => {
      cancelled = true;
      docRef.current = null;
      if (taskRef.current) {
        void taskRef.current.destroy();
        taskRef.current = null;
      }
    };
  }, [path]);

  useEffect(() => {
    const pdfDoc = docRef.current;
    const canvas = canvasRef.current;
    if (!pdfDoc || !canvas || numPages === 0 || loading) return;

    let renderTask: pdfjsLib.RenderTask | null = null;
    let cancelled = false;

    const renderPage = async () => {
      try {
        const page = await pdfDoc.getPage(pageNum);
        if (cancelled) return;
        const dpr = Math.min(window.devicePixelRatio || 1, 2);
        const viewport = page.getViewport({ scale });
        canvas.width = Math.floor(viewport.width * dpr);
        canvas.height = Math.floor(viewport.height * dpr);
        canvas.style.width = `${Math.floor(viewport.width)}px`;
        canvas.style.height = `${Math.floor(viewport.height)}px`;

        const ctx = canvas.getContext('2d');
        if (!ctx) return;
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        renderTask = page.render({ canvasContext: ctx, canvas, viewport });
        await renderTask.promise;
      } catch (err) {
        if (cancelled) return;
        const msg = err instanceof Error ? err.message : String(err);
        if (!msg.includes('RenderingCancelledException')) {
          setError(msg);
        }
      }
    };

    void renderPage();
    return () => {
      cancelled = true;
      renderTask?.cancel();
    };
  }, [pageNum, scale, numPages, loading]);

  const title = path.split('/').pop() ?? path;

  return (
    <div className="knote-pdf-viewer" data-testid="pdf-viewer">
      <div className="knote-pdf-toolbar">
        <div className="knote-pdf-title">
          <FileType size={15} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
          <span className="knote-ellipsis">{title}</span>
        </div>

        <div className="knote-pdf-controls">
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="上一页"
            disabled={pageNum <= 1}
            onClick={() => setPageNum((p) => Math.max(1, p - 1))}
          >
            <ChevronLeft size={15} />
          </button>
          <span className="knote-pill" data-testid="pdf-page-indicator">
            {numPages > 0 ? `${pageNum} / ${numPages}` : '—'}
          </span>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="下一页"
            disabled={pageNum >= numPages}
            onClick={() => setPageNum((p) => Math.min(numPages, p + 1))}
          >
            <ChevronRight size={15} />
          </button>

          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="缩小"
            onClick={() => setScale((s) => Math.max(0.6, Number((s - 0.15).toFixed(2))))}
          >
            <ZoomOut size={15} />
          </button>
          <span className="knote-pill">{Math.round(scale * 100)}%</span>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="放大"
            onClick={() => setScale((s) => Math.min(2.5, Number((s + 0.15).toFixed(2))))}
          >
            <ZoomIn size={15} />
          </button>
        </div>
      </div>

      <div className="knote-pdf-stage">
        {loading ? (
          <div className="knote-pdf-state">正在渲染 PDF 文档…</div>
        ) : error ? (
          <div className="knote-pdf-state knote-pdf-error">{error}</div>
        ) : (
          <canvas ref={canvasRef} className="knote-pdf-canvas" data-testid="pdf-canvas" />
        )}
      </div>
    </div>
  );
}
