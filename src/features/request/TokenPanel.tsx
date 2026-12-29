import { useCallback, useEffect, useState } from "react";
import * as api from "../../api";
import type { Auth, SignInStep, TokenStatus } from "../../api";
import { Button } from "../../components/Button";
import { useLibrary } from "../../state/library";
import { inform, reportError } from "../../state/notice";

const timeFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "short", timeStyle: "short" });

/** The access token that belongs to the OAuth 2.0 settings of a request. */
export function TokenPanel({ request, auth }: { request: string; auth: Auth }) {
  const [status, setStatus] = useState<TokenStatus | null>(null);
  const [step, setStep] = useState<SignInStep | null>(null);
  const [busy, setBusy] = useState(false);
  const flushDraft = useLibrary((state) => state.flushDraft);

  const refresh = useCallback(async () => {
    await flushDraft(request);
    setStatus(await api.tokenStatus(request));
  }, [request, flushDraft]);
  useEffect(() => {
    const timer = setTimeout(() => void refresh().catch(reportError), 400);
    return () => clearTimeout(timer);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- other settings have another token
  }, [refresh, auth]);
  // Leaving the tab stops waiting for the browser.
  useEffect(() => () => void api.cancelRequest(request).catch(reportError), [request]);

  const signIn = async () => {
    setBusy(true);
    try {
      await flushDraft(request);
      await api.signIn(request, setStep);
      await refresh();
      inform("Signed in.");
    } catch (error) {
      reportError(error);
    } finally {
      setBusy(false);
      setStep(null);
    }
  };
  const forget = () => void api.forgetToken(request).then(refresh).catch(reportError);
  const copy = (text: string) => void navigator.clipboard.writeText(text).catch(reportError);

  let text = "No access token yet.";
  if (status?.available) {
    const expires = status.expires_at;
    if (expires === null) text = "Signed in.";
    else if (!status.expired) text = `Signed in. The token is valid until ${timeFormat.format(expires)}.`;
    else text = "The token has expired.";
    if (status.renewable) text += " It is renewed automatically.";
  }

  return (
    <div className="flex flex-col gap-2 border-t border-line pt-3">
      {step?.code && (
        <p>
          Enter the code <strong className="font-mono text-base select-text">{step.code}</strong> on the page
          in your browser.
        </p>
      )}
      {step && (
        <p className="text-muted">
          Waiting for the browser. If no page opened:{" "}
          <button type="button" className="underline underline-offset-2" onClick={() => copy(step.url)}>
            Copy the address
          </button>
        </p>
      )}
      {!busy && <output>{text}</output>}
      <div className="flex gap-2">
        {busy ? (
          <Button onClick={() => void api.cancelRequest(request)}>Cancel</Button>
        ) : (
          <Button onClick={() => void signIn()}>{status?.available ? "Sign in again" : "Sign in"}</Button>
        )}
        {status?.available && !busy && <Button onClick={forget}>Sign out</Button>}
      </div>
    </div>
  );
}
