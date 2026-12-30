import type { SignInStep } from "../api";
import { reportError } from "../state/notice";

/** What to do while the application waits for the browser. */
export function SignInNotice({ step }: { step: SignInStep }) {
  const copy = () => void navigator.clipboard.writeText(step.url).catch(reportError);
  return (
    <>
      {step.code && (
        <p>
          Enter the code <strong className="font-mono text-base select-text">{step.code}</strong> on the page
          in your browser.
        </p>
      )}
      <p className="text-muted">
        Waiting for the browser. If no page opened:{" "}
        <button type="button" className="underline underline-offset-2" onClick={copy}>
          Copy the address
        </button>
      </p>
    </>
  );
}
