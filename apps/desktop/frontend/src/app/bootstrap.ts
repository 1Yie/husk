import { loadDesktopPreferences } from '@/lib/desktop-preferences';
import '@/index.css';

// Store modules read their initial values as soon as the app is imported.
void loadDesktopPreferences().then(() => import('./main'));
