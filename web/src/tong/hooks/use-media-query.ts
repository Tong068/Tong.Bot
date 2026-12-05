// Adapted from SnowLuma. Copyright (C) 2026 SnowLumaDevs. See web/licenses/SnowLuma-LICENSE.txt.
import { useEffect, useState } from 'react';
import { FINE_POINTER_QUERY } from '@/tong/lib/utils';
export function useMediaQuery(query: string) {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const media = window.matchMedia(query); const update = () => setMatches(media.matches);
    update(); media.addEventListener('change', update);
    return () => media.removeEventListener('change', update);
  }, [query]);
  return matches;
}
export function useDesktopSidebar() {
  const wide = useMediaQuery('(min-width: 768px)');
  const fine = useMediaQuery(FINE_POINTER_QUERY);
  return wide && fine;
}
