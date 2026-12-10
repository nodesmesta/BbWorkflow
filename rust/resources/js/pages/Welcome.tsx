import { Head } from '@inertiajs/react';

interface Props {
    laravelVersion: string;
    units: Array<{
        id: number;
        unit_id: string;
        status: string;
        commit: string;
        contract_path: string;
        blocker: string | null;
        report_path: string | null;
    }>;
}

export default function Welcome({ laravelVersion, units }: Props) {
    return (
        <>
            <Head title="Immunefy Workflow" />
            <main className="mx-auto flex min-h-screen max-w-4xl flex-col justify-center gap-6 px-6 text-zinc-900 dark:text-zinc-100">
                <div>
                    <p className="text-sm font-semibold uppercase tracking-[0.2em] text-rose-600">Immunefy</p>
                    <h1 className="mt-3 text-4xl font-semibold tracking-tight">Audit workflow control plane</h1>
                    <p className="mt-4 max-w-2xl text-lg leading-8 text-zinc-600 dark:text-zinc-400">
                        Review imported audit units here. Start one unit at a time with the Laravel Rust command line;
                        durable workflows keep active work resumable after worker restarts.
                    </p>
                </div>
                <section className="w-full overflow-hidden rounded-xl border border-zinc-200 dark:border-zinc-800">
                    <div className="border-b border-zinc-200 px-5 py-4 dark:border-zinc-800">
                        <h2 className="font-semibold">Recent audit units</h2>
                        <p className="mt-1 text-sm text-zinc-500">Latest 50 units in the application database.</p>
                    </div>
                    {units.length === 0 ? (
                        <p className="px-5 py-8 text-sm text-zinc-500">No units imported yet.</p>
                    ) : (
                        <ul className="divide-y divide-zinc-200 dark:divide-zinc-800">
                            {units.map((unit) => (
                                <li key={unit.id} className="px-5 py-4">
                                    <div className="flex flex-wrap items-center justify-between gap-2">
                                        <code className="text-sm">#{unit.id} · {unit.unit_id}</code>
                                        <span className="rounded-full bg-zinc-100 px-2.5 py-1 text-xs font-medium dark:bg-zinc-800">
                                            {unit.status}
                                        </span>
                                    </div>
                                    <p className="mt-2 break-all text-sm text-zinc-600 dark:text-zinc-400">
                                        {unit.contract_path} <span aria-hidden="true">·</span> {unit.commit.slice(0, 12)}
                                    </p>
                                    {unit.blocker && <p className="mt-2 text-sm text-amber-700 dark:text-amber-400">{unit.blocker}</p>}
                                    {unit.report_path && <p className="mt-2 break-all text-xs text-zinc-500">Report: {unit.report_path}</p>}
                                </li>
                            ))}
                        </ul>
                    )}
                </section>
                <p className="text-sm text-zinc-500">Laravel Rust {laravelVersion}</p>
            </main>
        </>
    );
}
