import { useEffect, useRef, useState } from 'react';
import { AlertCircle, Pause, Play, Volume2 } from 'lucide-react';
import { coreClient } from '../lib/coreClient';

interface AudioTimelineBarProps {
  notePath: string;
  audioRefPath: string;
  seekRequest: { sec: number; seq: number } | null;
  onTimeUpdate: (sec: number | null) => void;
}

const SPEEDS = [1, 1.25, 1.5, 2] as const;

function formatTime(sec: number): string {
  if (!Number.isFinite(sec) || sec < 0) return '00:00';
  const total = Math.floor(sec);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) {
    return `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  }
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
}

function resolveRelativeLexical(notePath: string, target: string): string {
  const cleanTarget = target.trim().replace(/^["']|["']$/g, '');
  if (!cleanTarget.startsWith('./') && !cleanTarget.startsWith('../')) {
    return cleanTarget.replace(/^\/+/, '');
  }
  const parts = notePath.split('/').slice(0, -1);
  for (const seg of cleanTarget.split('/')) {
    if (!seg || seg === '.') continue;
    if (seg === '..') {
      parts.pop();
    } else {
      parts.push(seg);
    }
  }
  return parts.join('/');
}

export function AudioTimelineBar({
  notePath,
  audioRefPath,
  seekRequest,
  onTimeUpdate,
}: AudioTimelineBarProps) {
  const audioElRef = useRef<HTMLAudioElement | null>(null);
  const pendingSeekRef = useRef<number | null>(null);

  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [resolvedLabel, setResolvedLabel] = useState<string>(audioRefPath);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [playing, setPlaying] = useState(false);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [speedIdx, setSpeedIdx] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setLoadError(null);
    setBlobUrl(null);
    setPlaying(false);
    setCurrentTime(0);
    setDuration(0);
    onTimeUpdate(null);

    const load = async () => {
      try {
        let resolved = await coreClient.resolveLink(audioRefPath, notePath);
        if (!resolved) {
          resolved = resolveRelativeLexical(notePath, audioRefPath);
        }
        if (cancelled) return;
        setResolvedLabel(resolved.split('/').pop() ?? audioRefPath);
        const asset = await coreClient.getAssetBlobUrl(resolved);
        if (cancelled) return;
        setBlobUrl(asset.url);
      } catch (err) {
        if (!cancelled) {
          setLoadError(
            err instanceof Error ? `音频加载失败：${err.message}` : '未能定位伴生音频文件',
          );
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    };

    void load();
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [notePath, audioRefPath]);

  useEffect(() => {
    if (!seekRequest) return;
    const el = audioElRef.current;
    const targetSec = Math.max(0, seekRequest.sec);
    if (!el || el.readyState < 1) {
      pendingSeekRef.current = targetSec;
      setCurrentTime(targetSec);
      onTimeUpdate(targetSec);
      return;
    }
    const clamped =
      Number.isFinite(el.duration) && el.duration > 0
        ? Math.min(targetSec, el.duration)
        : targetSec;
    el.currentTime = clamped;
    setCurrentTime(clamped);
    onTimeUpdate(clamped);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [seekRequest?.seq]);

  useEffect(() => {
    const el = audioElRef.current;
    if (el) {
      el.playbackRate = SPEEDS[speedIdx];
    }
  }, [speedIdx, blobUrl]);

  const togglePlay = async () => {
    const el = audioElRef.current;
    if (!el || !blobUrl) return;
    if (el.paused) {
      try {
        await el.play();
      } catch {
        // Ignore autoplay rejection in non-gesture environments.
      }
    } else {
      el.pause();
    }
  };

  const handleCycleSpeed = () => {
    setSpeedIdx((prev) => (prev + 1) % SPEEDS.length);
  };

  const handleScrub = (nextSec: number) => {
    const el = audioElRef.current;
    setCurrentTime(nextSec);
    onTimeUpdate(nextSec);
    if (el) {
      el.currentTime = nextSec;
    }
  };

  return (
    <div className="knote-audio-bar" data-testid="audio-timeline-bar">
      {blobUrl && (
        <audio
          ref={audioElRef}
          src={blobUrl}
          preload="metadata"
          data-testid="audio-element"
          onLoadedMetadata={(e) => {
            const el = e.currentTarget;
            const dur = Number.isFinite(el.duration) ? el.duration : 0;
            setDuration(dur);
            el.playbackRate = SPEEDS[speedIdx];
            if (pendingSeekRef.current !== null) {
              const clamped = dur > 0 ? Math.min(pendingSeekRef.current, dur) : pendingSeekRef.current;
              pendingSeekRef.current = null;
              el.currentTime = clamped;
              setCurrentTime(clamped);
              onTimeUpdate(clamped);
            }
          }}
          onTimeUpdate={(e) => {
            const t = e.currentTarget.currentTime;
            setCurrentTime(t);
            onTimeUpdate(t);
          }}
          onSeeked={(e) => {
            const t = e.currentTarget.currentTime;
            setCurrentTime(t);
            onTimeUpdate(t);
          }}
          onPlay={() => setPlaying(true)}
          onPause={() => setPlaying(false)}
          onEnded={() => setPlaying(false)}
          onError={() => setLoadError('音频格式无法解码或文件已损坏')}
        />
      )}

      {loadError ? (
        <div className="knote-audio-error">
          <AlertCircle size={14} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
          <span className="knote-ellipsis">{loadError}</span>
        </div>
      ) : (
        <>
          <button
            type="button"
            className="knote-audio-play-btn"
            data-testid="audio-play-toggle"
            disabled={loading || !blobUrl}
            aria-label={playing ? '暂停播放' : '播放录音'}
            onClick={() => void togglePlay()}
          >
            {playing ? <Pause size={13} fill="currentColor" /> : <Play size={13} fill="currentColor" style={{ marginLeft: 1.5 }} />}
          </button>

          <span className="knote-audio-time" data-testid="audio-current-time">
            {formatTime(currentTime)}
          </span>

          <input
            type="range"
            className="knote-audio-scrubber"
            data-testid="audio-scrubber"
            aria-label="播放进度"
            min={0}
            max={duration > 0 ? duration : 1}
            step={0.05}
            value={Math.min(currentTime, duration > 0 ? duration : 1)}
            disabled={loading || !blobUrl}
            onChange={(e) => handleScrub(Number(e.target.value))}
          />

          <span className="knote-audio-time knote-audio-duration">
            {loading ? '--:--' : formatTime(duration)}
          </span>

          <button
            type="button"
            className="knote-audio-speed-btn"
            data-testid="audio-speed-btn"
            title="切换倍速"
            onClick={handleCycleSpeed}
          >
            {SPEEDS[speedIdx]}x
          </button>

          <div className="knote-audio-file-chip" title={audioRefPath}>
            <Volume2 size={12} style={{ flexShrink: 0, opacity: 0.75 }} />
            <span className="knote-ellipsis">{resolvedLabel}</span>
          </div>
        </>
      )}
    </div>
  );
}
