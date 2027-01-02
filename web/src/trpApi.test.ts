// What's asked of trunkrecorder.pro from the page: one wording for why there's no answer. `npm test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { askTrp, findPlaces } from "./trpApi.ts";

const says = (status: number, body: string) => (async () => new Response(body, { status })) as typeof fetch;
const why = (get: typeof fetch, post?: string) => askTrp("https://d.example/x", "The lookup failed", { get, post }).then(() => "answered", (e: Error) => e.message);

test("no answer is said one way: its own reason, too many, a bare status, none at all", async () => {
  assert.equal(await why(says(400, '{"error":"No such thing."}')), "The lookup failed: No such thing.");
  assert.equal(await why(says(429, '{"error":"slow down"}')), "The lookup failed: too many requests from this address for now. Try again later.");
  assert.equal(await why(says(502, "<html>")), "The lookup failed: HTTP 502");
  assert.equal(await why(says(200, "<html>")), "The lookup failed: the answer couldn't be read");
  assert.equal(await why(() => Promise.reject(new Error("offline"))), "Couldn't reach https://d.example (offline).");
  assert.equal(await askTrp("https://d.example/x", "f", { get: says(404, "") }), null, "not there: none");
  assert.equal(await why(says(404, ""), "{}"), "The lookup failed: HTTP 404", "nothing takes what's sent");
});

test("places: cities and ZIP codes, not states; unreachable isn't the same as none", async () => {
  const places = '{"places":[{"kind":"state","name":"Virginia","state":"VA","lat":1,"lon":2},{"kind":"city","name":"Arlington","state":"VA","lat":38.9,"lon":-77.1}]}';
  assert.deepEqual(await findPlaces("https://d.example", "Arlington", says(200, places)), [{ name: "Arlington", state: "VA", lat: 38.9, lon: -77.1 }]);
  await assert.rejects(findPlaces("https://d.example", "x", says(503, "")), /HTTP 503/);
});
