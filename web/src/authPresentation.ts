import { t } from "./i18n.ts";

type AuthStateKey = "initial" | "uninitialized" | "protected" | "disabled" | "unknown" | "offline";

const authTones: Record<AuthStateKey, string> = {
  initial: "text-muted",
  uninitialized: "warning",
  protected: "success",
  disabled: "danger-text",
  unknown: "text-muted",
  offline: "text-muted",
};

export interface AuthPresentation {
  readonly state: AuthStateKey;
  readonly tone: string;
  readonly label: string;
  readonly admin: string;
  readonly description: string;
}

function makeAuthPresentation(key: AuthStateKey): AuthPresentation {
  return {
    state: key,
    tone: authTones[key],
    get label() { return t(`auth.${key}.label`); },
    get admin() { return t(`auth.${key}.admin`); },
    get description() { return t(`auth.${key}.desc`); },
  };
}

const authStates: Record<AuthStateKey, AuthPresentation> = {
  initial: makeAuthPresentation("initial"),
  uninitialized: makeAuthPresentation("uninitialized"),
  protected: makeAuthPresentation("protected"),
  disabled: makeAuthPresentation("disabled"),
  unknown: makeAuthPresentation("unknown"),
  offline: makeAuthPresentation("offline"),
};

export function authPresentation(status: string | null): AuthPresentation {
  if (status === null) return authStates.initial;
  return status === "protected" || status === "disabled" || status === "uninitialized" || status === "offline"
    ? authStates[status] : authStates.unknown;
}
