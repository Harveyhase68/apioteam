import type { ReactNode } from "react";
import type { Auth } from "../../api";
import { SecretInput } from "../../components/SecretInput";
import { VariableText } from "../../components/VariableText";
import { TokenPanel } from "./TokenPanel";

type AuthType = Auth["type"];
type AuthOf<Type extends AuthType> = Extract<Auth, { type: Type }>;
type Grant = AuthOf<"oauth2">["grant"];

const names: Record<AuthType, string> = {
  none: "None",
  bearer: "Bearer token",
  basic: "Basic",
  api_key: "API key",
  oauth2: "OAuth 2.0",
  jwt_bearer: "JSON Web Token",
  oauth1: "OAuth 1.0",
};

const empty: { [Type in AuthType]: AuthOf<Type> } = {
  none: { type: "none" },
  bearer: { type: "bearer", token: "" },
  basic: { type: "basic", username: "", password: "" },
  api_key: { type: "api_key", name: "X-API-Key", value: "", placement: "header" },
  oauth2: {
    type: "oauth2",
    grant: { flow: "authorization_code", authorization_url: "" },
    token_url: "",
    client_id: "",
    client_secret: null,
    scopes: [],
  },
  jwt_bearer: { type: "jwt_bearer", algorithm: "HS256", claims: "{\n  \n}", key: "" },
  oauth1: {
    type: "oauth1",
    signature_method: "HMAC-SHA1",
    consumer_key: "",
    consumer_secret: "",
    token: "",
    token_secret: "",
  },
};

const algorithms = ["HS", "RS", "PS", "ES"].flatMap((family) =>
  ["256", "384", "512"].filter((size) => family !== "ES" || size !== "512").map((size) => family + size),
);

const input = "w-full rounded border border-line bg-raised px-2 py-1 font-mono text-xs";

export function AuthEditor({
  request,
  auth,
  onChange,
}: {
  request: string;
  auth: Auth;
  /** `edited` names what changed, so that typing is undone as one step. */
  onChange: (auth: Auth, edited: string) => void;
}) {
  return (
    <div className="flex max-w-[60ch] flex-col gap-3">
      <Choice
        label="Type"
        value={auth.type}
        options={Object.entries(names) as [AuthType, string][]}
        onChange={(type) => onChange(empty[type], "type")}
      />
      {auth.type === "none" ? (
        <p className="text-muted">The request is sent without authentication.</p>
      ) : (
        // Remounted per type, so that no typed secret moves to another field.
        <Fields key={auth.type} request={request} auth={auth} onChange={onChange} />
      )}
    </div>
  );
}

function Fields({
  request,
  auth,
  onChange,
}: {
  request: string;
  auth: Exclude<Auth, { type: "none" }>;
  onChange: (auth: Auth, edited: string) => void;
}) {
  const set = (change: object) => onChange({ ...auth, ...change } as Auth, Object.keys(change).join());
  const text = (label: string, name: string, value: string, hint?: string) => (
    <Labeled label={label}>
      <VariableText
        aria-label={label}
        placeholder={hint}
        value={value}
        className={input}
        onChange={(event) => set({ [name]: event.target.value })}
      />
    </Labeled>
  );

  switch (auth.type) {
    case "bearer":
      return (
        <Labeled label="Token">
          <SecretInput label="Token" value={auth.token} onChange={(token) => set({ token })} />
        </Labeled>
      );
    case "basic":
      return (
        <>
          {text("User name", "username", auth.username)}
          <Labeled label="Password">
            <SecretInput label="Password" value={auth.password} onChange={(password) => set({ password })} />
          </Labeled>
        </>
      );
    case "api_key":
      return (
        <>
          {text("Name", "name", auth.name)}
          <Labeled label="Value">
            <SecretInput label="Value" value={auth.value} onChange={(value) => set({ value })} />
          </Labeled>
          <Choice
            label="Send in"
            value={auth.placement}
            options={[
              ["header", "Header"],
              ["query", "Query"],
            ]}
            onChange={(placement) => set({ placement })}
          />
        </>
      );
    case "jwt_bearer":
      return (
        <>
          <Choice
            label="Algorithm"
            value={auth.algorithm}
            options={[...algorithms, "EdDSA"].map((name) => [name, name])}
            onChange={(algorithm) => set({ algorithm })}
          />
          <Labeled label="Claims">
            <span className="block h-32">
              <VariableText
                multiline
                aria-label="Claims"
                value={auth.claims}
                className={`${input} resize-none`}
                onChange={(event) => set({ claims: event.target.value })}
              />
            </span>
          </Labeled>
          <Labeled label={auth.algorithm.startsWith("HS") ? "Secret" : "Private key (PEM)"}>
            <SecretInput
              multiline={!auth.algorithm.startsWith("HS")}
              label="Signing key"
              value={auth.key}
              onChange={(key) => set({ key })}
            />
          </Labeled>
        </>
      );
    case "oauth1":
      return (
        <>
          <Choice
            label="Signature"
            value={auth.signature_method}
            options={["HMAC-SHA1", "HMAC-SHA256", "PLAINTEXT"].map((name) => [name, name])}
            onChange={(signature_method) => set({ signature_method })}
          />
          {text("Consumer key", "consumer_key", auth.consumer_key)}
          <Labeled label="Consumer secret">
            <SecretInput
              label="Consumer secret"
              value={auth.consumer_secret}
              onChange={(consumer_secret) => set({ consumer_secret })}
            />
          </Labeled>
          {text("Token", "token", auth.token)}
          <Labeled label="Token secret">
            <SecretInput
              label="Token secret"
              value={auth.token_secret}
              onChange={(token_secret) => set({ token_secret })}
            />
          </Labeled>
        </>
      );
    case "oauth2": {
      const { grant } = auth;
      const setGrant = (change: Partial<Grant>) => set({ grant: { ...grant, ...change } });
      return (
        <>
          <Choice
            label="Sign in with"
            value={grant.flow}
            options={[
              ["authorization_code", "Browser (authorization code with PKCE)"],
              ["client_credentials", "Client credentials"],
              ["device_code", "Code on another device"],
            ]}
            onChange={(flow) => {
              const url =
                flow === "authorization_code"
                  ? { authorization_url: "" }
                  : flow === "device_code"
                    ? { device_authorization_url: "" }
                    : {};
              set({ grant: { flow, ...url } });
            }}
          />
          {grant.flow !== "client_credentials" && (
            <Labeled label={grant.flow === "device_code" ? "Device authorization URL" : "Authorization URL"}>
              <VariableText
                aria-label="Authorization URL"
                placeholder="https://"
                className={input}
                value={
                  grant.flow === "device_code" ? grant.device_authorization_url : grant.authorization_url
                }
                onChange={(event) =>
                  setGrant({
                    [grant.flow === "device_code" ? "device_authorization_url" : "authorization_url"]:
                      event.target.value,
                  })
                }
              />
            </Labeled>
          )}
          {text("Token URL", "token_url", auth.token_url, "https://")}
          {text("Client ID", "client_id", auth.client_id)}
          <Labeled label="Client secret, if there is one">
            <SecretInput
              label="Client secret"
              value={auth.client_secret ?? ""}
              onChange={(secret) => set({ client_secret: secret === "" ? null : secret })}
            />
          </Labeled>
          <Labeled label="Scopes, separated by spaces">
            <VariableText
              aria-label="Scopes"
              value={auth.scopes.join(" ")}
              className={input}
              onChange={(event) => set({ scopes: event.target.value.split(" ") })}
            />
          </Labeled>
          {grant.flow === "authorization_code" && (
            <Labeled label="Port of the redirect address http://127.0.0.1:port/callback">
              <input
                aria-label="Redirect port"
                inputMode="numeric"
                placeholder="Any free port"
                className={input}
                value={grant.redirect_port ?? ""}
                onChange={(event) => {
                  const port = Number(event.target.value.replace(/\D/g, "").slice(0, 5));
                  setGrant({ redirect_port: port > 0 && port < 65536 ? port : undefined });
                }}
              />
            </Labeled>
          )}
          <TokenPanel request={request} auth={auth} />
        </>
      );
    }
  }
}

function Labeled({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div>
      <p className="mb-1 text-muted">{label}</p>
      {children}
    </div>
  );
}

function Choice<Value extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: Value;
  options: (readonly [Value, string])[] | string[][];
  onChange: (value: Value) => void;
}) {
  return (
    <Labeled label={label}>
      <select
        aria-label={label}
        value={value}
        className="w-full rounded border border-line bg-raised px-2 py-1"
        onChange={(event) => onChange(event.target.value as Value)}
      >
        {options.map(([id, name]) => (
          <option key={id} value={id}>
            {name}
          </option>
        ))}
      </select>
    </Labeled>
  );
}
