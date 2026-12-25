export class CoreApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(message: string, status = 500, code = 'internal_error') {
    super(message);
    this.name = 'CoreApiError';
    this.status = status;
    this.code = code;
  }
}

export interface CoreErrorPayload {
  status: number;
  code: string;
  message: string;
}

export function isCoreErrorPayload(value: unknown): value is CoreErrorPayload {
  if (typeof value !== 'object' || value === null) return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.status === 'number' &&
    typeof record.code === 'string' &&
    typeof record.message === 'string'
  );
}

export function toCoreApiError(err: unknown): CoreApiError {
  if (err instanceof CoreApiError) {
    return err;
  }
  if (isCoreErrorPayload(err)) {
    return new CoreApiError(err.message, err.status, err.code);
  }
  if (err instanceof Error) {
    return new CoreApiError(err.message, 500, 'internal_error');
  }
  if (typeof err === 'string') {
    return new CoreApiError(err, 500, 'internal_error');
  }
  return new CoreApiError('未知错误', 500, 'internal_error');
}
