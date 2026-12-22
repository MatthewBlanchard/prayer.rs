/**
 * Typed client errors for Setpoint HTTP / in-process consumers.
 */

export class SetpointError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(message: string, status = 500, code = "setpoint_error") {
    super(message);
    this.name = "SetpointError";
    this.status = status;
    this.code = code;
  }
}

export class SetpointBusyError extends SetpointError {
  constructor(message: string) {
    super(message, 409, "account_busy");
    this.name = "SetpointBusyError";
  }
}

export class SetpointNotFoundError extends SetpointError {
  constructor(message: string, code = "not_found") {
    super(message, 404, code);
    this.name = "SetpointNotFoundError";
  }
}

export class SetpointValidationError extends SetpointError {
  constructor(message: string) {
    super(message, 400, "validation_error");
    this.name = "SetpointValidationError";
  }
}
