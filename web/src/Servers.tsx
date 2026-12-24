import { ActButton } from "./kit";
import { plural } from "./format";
import type { ServerAction, ServerRow } from "./types";
import "./Servers.css";

/**
 * Your own machines, each with the button that gives it back: whoever wants to play a game looks here.
 * A cloud server is only listed while it's given back, so that nobody forgets it.
 */
export function Servers({
  servers,
  onAct,
}: {
  servers: ServerRow[];
  onAct: (name: string, action: ServerAction) => Promise<void>;
}) {
  const shown = servers.filter((server) => server.place === "local" || server.drained);
  if (shown.length === 0) return null;
  return (
    <section className="servers" aria-labelledby="servers-heading">
      <h2 id="servers-heading">Your machines</h2>
      <ul className="servers-list">
        {shown.map((server) => (
          <li className={`servers-card${server.drained ? " servers-drained" : ""}`} key={server.name}>
            <div>
              <h3>{server.name}</h3>
              <p className="servers-state">{stateOf(server)}</p>
            </div>
            {server.drained ? (
              <ActButton
                label="Use it again"
                tone="primary"
                onAct={() => onAct(server.name, { on: false, now: false })}
              />
            ) : (
              <ActButton
                label="Give it back"
                confirm={`Nothing new starts on ${server.name}. What runs there goes on with another model, which may cost money. Go ahead?`}
                onAct={() => onAct(server.name, { on: true, now: true })}
              />
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

function stateOf({ drained, running }: ServerRow): string {
  if (!drained) return running > 0 ? `${plural(running, "job")} working` : "Nothing running";
  return running > 0 ? `Given back, ${plural(running, "job")} still finishing` : "Given back: ork leaves it alone";
}
