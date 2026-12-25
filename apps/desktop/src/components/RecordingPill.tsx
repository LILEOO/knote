import { Square } from 'lucide-react';
import type { RecordingSession, RecordingState } from '../lib/coreClient';

interface RecordingPillProps {
  state: RecordingState;
  session: RecordingSession | null;
  elapsedSec: number;
  micDb: number;
  sysDb: number;
  stopping: boolean;
  onStop: () => void;
}

function dbToMeterScale(db: number): number {
  if (!Number.isFinite(db)) return 0.14;
  // Map [-60dB .. -6dB] -> [0.16 .. 1.0]
  const norm = (db + 60) / 54;
  return Math.max(0.16, Math.min(1, norm));
}

function formatTimer(sec: number): string {
  const total = Math.max(0, Math.floor(sec));
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
}

export function RecordingPill({
  state,
  session,
  elapsedSec,
  micDb,
  sysDb,
  stopping,
  onStop,
}: RecordingPillProps) {
  const visible = state === 'recording' || state === 'stopping';
  const micScale = dbToMeterScale(micDb);
  const sysScale = dbToMeterScale(sysDb);

  const modeLabel =
    session?.mode === 'mic'
      ? '麦克风'
      : session?.mode === 'system'
        ? '系统音'
        : '双轨';

  return (
    <div
      className="knote-recording-pill"
      data-visible={visible}
      data-testid="recording-pill"
      role="status"
      aria-live="polite"
      aria-hidden={!visible}
    >
      <span className="knote-rec-dot" aria-hidden="true" />
      <span className="knote-rec-label">{modeLabel}</span>

      <div className="knote-rec-meters" aria-hidden="true" title="左轨: 我 / 右轨: 对方">
        <div className="knote-rec-meter-col">
          <span
            className="knote-rec-bar is-mic"
            style={{ transform: `scaleY(${(micScale * 0.72).toFixed(3)})` }}
          />
          <span
            className="knote-rec-bar is-mic"
            style={{ transform: `scaleY(${micScale.toFixed(3)})` }}
          />
        </div>
        <div className="knote-rec-meter-col">
          <span
            className="knote-rec-bar is-sys"
            style={{ transform: `scaleY(${sysScale.toFixed(3)})` }}
          />
          <span
            className="knote-rec-bar is-sys"
            style={{ transform: `scaleY(${(sysScale * 0.68).toFixed(3)})` }}
          />
        </div>
      </div>

      <span className="knote-rec-timer" data-testid="recording-timer">
        {state === 'stopping' || stopping ? '保存中…' : formatTimer(elapsedSec)}
      </span>

      <button
        type="button"
        className="knote-rec-stop-btn"
        data-testid="recording-pill-stop"
        disabled={state === 'stopping' || stopping}
        onClick={onStop}
      >
        <Square size={10} fill="currentColor" />
        <span>停止</span>
      </button>
    </div>
  );
}
