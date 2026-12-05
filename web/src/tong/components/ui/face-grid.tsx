// Adapted from SnowLuma. Copyright (C) 2026 SnowLumaDevs. See web/licenses/SnowLuma-LICENSE.txt.
// FaceGrid — pick a QQ system face id.
//
// QQ-NT uses the catalog's qSid as the wire index. The legacy gtimg CDN ids
// no longer line up with what the client renders (CDN 100 = 微笑, while the
// client's qSid 100 = 糗大了), so showing the old sprites next to a manual id
// box is actively misleading. When an account context is available we load the
// live 0x9154_1 catalog and render qSid + qDes; without it we fall back to the
// classic CDN sprite grid.
import { useEffect, useMemo, useState } from 'react';
import { Input } from '@/tong/components/ui/input';
import { useApi } from '@/tong/lib/api';
import { cn } from '@/tong/lib/utils';

interface FaceOption {
    id: string;
    name: string;
    pack: string;
}

interface CatalogPayload {
    packs?: Array<{
        pack_name?: string;
        emojis?: Array<{ q_sid?: string; q_des?: string }>;
    }>;
}

type ApiClient = ReturnType<typeof useApi>;

// Fallback only: ids that resolve on the gtimg CDN. Curated to avoid the gaps
// in the 0..170 range (deprecated / never-existed ids) that would 404.
const CLASSIC_FACE_IDS: number[] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 19, 20, 21, 22, 23, 24, 25, 26,
    27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 41, 42, 43, 46, 49, 53, 60, 63, 64, 66, 74,
    75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 96, 97, 98, 99, 100, 101, 102, 103,
    104, 106, 109, 111, 116, 118, 120, 122, 123, 124, 125, 129, 144, 147, 171, 173, 174, 175, 176,
    179, 180, 181, 182, 183, 201, 203, 212, 214, 219, 222, 227,
];

const faceUrl = (id: number) => `https://qzonestyle.gtimg.cn/qzone/em/e${id}.png`;

const catalogCache = new Map<string, Promise<FaceOption[]>>();

function loadCatalog(api: ApiClient, uin: string): Promise<FaceOption[]> {
    let pending = catalogCache.get(uin);

    if (!pending) {
        pending = api.debug
            .invoke(uin, 'fetch_sys_faces', { refresh: false })
            .then((res) => {
                const packs = (res.data as CatalogPayload | undefined)?.packs ?? [];
                const seen = new Set<string>();
                const options: FaceOption[] = [];

                for (const pack of packs) {
                    for (const emoji of pack.emojis ?? []) {
                        const id = emoji.q_sid ?? '';

                        if (!/^\d+$/.test(id) || seen.has(id)) {
                            continue;
                        }

                        seen.add(id);
                        options.push({
                            id,
                            name: (emoji.q_des ?? '').replace(/^\//, ''),
                            pack: pack.pack_name ?? '',
                        });
                    }
                }

                options.sort((a, b) => Number(a.id) - Number(b.id));
                return options;
            })
            .catch(() => []);

        catalogCache.set(uin, pending);
    }

    return pending;
}

export function FaceGrid({
    value,
    onChange,
    uin,
}: {
    value: string;
    onChange: (v: string) => void;
    /** Account context for the live catalog; omitted → classic sprite fallback. */
    uin?: string;
}) {
    const api = useApi();
    const [q, setQ] = useState('');
    const [broken, setBroken] = useState<Set<number>>(() => new Set());
    const [catalog, setCatalog] = useState<FaceOption[] | null>(null);

    useEffect(() => {
        if (!uin) {
            return;
        }

        let cancelled = false;

        void loadCatalog(api, uin).then((list) => {
            if (!cancelled) {
                setCatalog(list);
            }
        });

        return () => {
            cancelled = true;
        };
    }, [api, uin]);

    const query = q.trim().toLocaleLowerCase();

    const classicIds = useMemo(() => {
        const base = CLASSIC_FACE_IDS.filter((id) => !broken.has(id));

        return query ? base.filter((id) => String(id).includes(query)) : base;
    }, [broken, query]);

    const faceOptions = useMemo(() => {
        if (!catalog || catalog.length === 0) {
            return [];
        }

        if (!query) {
            return catalog;
        }

        return catalog.filter(
            (face) =>
                face.id.includes(query) ||
                face.name.toLocaleLowerCase().includes(query) ||
                face.pack.toLocaleLowerCase().includes(query),
        );
    }, [catalog, query]);

    const useCatalog = catalog !== null && catalog.length > 0;
    const selected = value.trim();
    const selectedOption = useCatalog ? catalog?.find((face) => face.id === selected) : undefined;

    return (
        <div className="flex flex-col gap-2">
            <div className="flex items-center gap-2">
                <Input
                    value={q}
                    onChange={(e) => setQ(e.target.value)}
                    placeholder={useCatalog ? '按名称或 id 过滤…' : '按 id 过滤…'}
                    className="h-8 flex-1"
                />
                <Input
                    value={value}
                    onChange={(e) => onChange(e.target.value.replace(/[^\d]/g, ''))}
                    placeholder="id"
                    inputMode="numeric"
                    className="h-8 w-20 text-center font-mono"
                    aria-label="表情 id"
                />
            </div>
            <div className="grid max-h-48 grid-cols-6 gap-1 overflow-auto rounded-xl border border-border/60 bg-muted/30 p-2 sm:grid-cols-8">
                {useCatalog
                    ? faceOptions.map((face) => (
                          <button
                              key={face.id}
                              type="button"
                              title={`${face.id} ${face.name}${face.pack ? ` (${face.pack})` : ''}`}
                              onClick={() => onChange(face.id)}
                              className={cn(
                                  'flex h-10 flex-col items-center justify-center rounded-lg px-1 transition-colors hover:bg-accent',
                                  selected === face.id &&
                                      'bg-primary/15 ring-1 ring-primary/50',
                              )}
                          >
                              <span className="max-w-full truncate text-[11px] leading-tight">
                                  {face.name || `#${face.id}`}
                              </span>
                              <span className="font-mono text-[10px] leading-tight text-muted-foreground">
                                  {face.id}
                              </span>
                          </button>
                      ))
                    : classicIds.map((id) => (
                          <button
                              key={id}
                              type="button"
                              title={`face ${id}`}
                              onClick={() => onChange(String(id))}
                              className={cn(
                                  'flex aspect-square items-center justify-center rounded-lg p-1 transition-colors hover:bg-accent',
                                  selected === String(id) &&
                                      'bg-primary/15 ring-1 ring-primary/50',
                              )}
                          >
                              <img
                                  src={faceUrl(id)}
                                  alt={`face ${id}`}
                                  className="h-full w-full object-contain"
                                  loading="lazy"
                                  onError={() =>
                                      setBroken((prev) => {
                                          const n = new Set(prev);
                                          n.add(id);
                                          return n;
                                      })
                                  }
                              />
                          </button>
                      ))}
                {(useCatalog ? faceOptions.length : classicIds.length) === 0 && (
                    <span className="col-span-full py-4 text-center text-xs text-muted-foreground">
                        无匹配表情
                    </span>
                )}
            </div>
            {selectedOption && (
                <span className="text-xs text-muted-foreground">
                    当前选择：id {selectedOption.id} · {selectedOption.name || '未命名'}
                    {selectedOption.pack ? `（${selectedOption.pack}）` : ''}
                </span>
            )}
        </div>
    );
}
