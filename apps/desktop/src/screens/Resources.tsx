import { useEffect, useState } from 'react';
import { type ApiError, type Snapshot, type Usage, call } from '../api';
import { Failure, Loading, bytes, providerName, useCall } from '../ui';

function Trace({ values, label }: { values: number[]; label: string }) {
  return (
    <svg className="trace" viewBox="0 0 300 60" preserveAspectRatio="none" role="img" aria-label={label}>
      <polyline points={values.map((v, i) => `${300 - (values.length - 1 - i) * 5},${58 - v * 0.56}`).join(' ')} />
    </svg>
  );
}

export function Resources() {
  const [samples, setSamples] = useState<Snapshot[]>([]);
  const [error, setError] = useState<ApiError>();
  const usage = useCall<Usage[]>('usage');
  useEffect(() => {
    const look = () => {
      if (document.hidden) return;
      call<Snapshot>('resource.snapshot').then(
        (s) => {
          setError(undefined);
          setSamples((old) => [...old.slice(-59), s]);
        },
        (e) => setError(e),
      );
    };
    look();
    const t = setInterval(look, 2000);
    return () => clearInterval(t);
  }, []);
  const s = samples.at(-1);
  if (error && !s) return <Failure error={error} retry={() => location.reload()} />;
  // The first reading has no CPU value yet, because CPU use is measured between two readings.
  if (!s || samples.length < 2) return <Loading />;
  const used = (s.memory_used / s.memory_total) * 100;
  return (
    <>
      <h1>Resources</h1>
      <div className="traces">
        <section>
          <h2>Processor</h2>
          <p>
            {Math.round(s.cpu_percent)}% of {s.cores} cores
          </p>
          <Trace values={samples.slice(1).map((x) => x.cpu_percent)} label="Processor use over the last two minutes" />
        </section>
        <section>
          <h2>Memory</h2>
          <p>
            {bytes(s.memory_used)} of {bytes(s.memory_total)} used ({Math.round(used)}%). Pressure is {s.pressure ?? 'unknown'}.
          </p>
          <Trace values={samples.slice(1).map((x) => (x.memory_used / x.memory_total) * 100)} label="Memory use over the last two minutes" />
        </section>
      </div>
      <section>
        <h2>Running agents and models</h2>
        <p className="hint">OpenPeak watches these. It stops only the models it started itself.</p>
        <table>
          <thead>
            <tr>
              <th>Program</th>
              <th>Process</th>
              <th>CPU</th>
              <th>Memory</th>
            </tr>
          </thead>
          <tbody>
            <tr>
              <th scope="row">OpenPeak service</th>
              <td />
              <td />
              <td>{bytes(s.openpeak_memory)}</td>
            </tr>
            {s.agents.map((a) => (
              <tr key={a.pid}>
                <th scope="row">
                  {a.name} {a.managed && <small>started by OpenPeak</small>}
                </th>
                <td>{a.pid}</td>
                <td>{Math.round(a.cpu_percent)}%</td>
                <td>{bytes(a.memory)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>
      <section>
        <h2>Tokens recorded in your conversations</h2>
        <p className="hint">Counted from imported history only. Your remaining allowance is not available to OpenPeak.</p>
        {usage.data?.length ? (
          <table>
            <thead>
              <tr>
                <th>Day</th>
                <th>Source</th>
                <th>Input</th>
                <th>From cache</th>
                <th>Output</th>
              </tr>
            </thead>
            <tbody>
              {usage.data.slice(0, 14).map((u) => (
                <tr key={u.day + u.provider}>
                  <th scope="row">{u.day}</th>
                  <td>{providerName(u.provider)}</td>
                  <td>{u.input.toLocaleString()}</td>
                  <td>{u.cached.toLocaleString()}</td>
                  <td>{u.output.toLocaleString()}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <p>No token counts found.</p>
        )}
      </section>
    </>
  );
}
