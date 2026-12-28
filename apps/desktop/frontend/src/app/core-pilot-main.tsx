import { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { TooltipProvider } from '@/components/ui/tooltip';
import {
	LeftSidebarToggle,
	TerminalToggle,
} from '@/components/layout-controls';
import { TerminalDock } from '@/features/terminal/components/terminal-dock';
import { MainLayout } from './layout/main-layout';
import { useLayoutStore } from './layout/layout-store';
import { Pilot, type CoreInfo } from './core-pilot';
import '@/index.css';

// Use the desktop shell without mounting the embedded agent store or its
// startup listeners. Only a managed desktop can create local terminals.
function CoreWindow() {
	const [sidebar, setSidebar] = useState<HTMLDivElement | null>(null);
	const [info, setInfo] = useState<CoreInfo>();
	return (
		<TooltipProvider>
			<MainLayout
				sidebar={<div className="h-full" ref={setSidebar} />}
				terminal={
					info?.managed ? <TerminalDock cwd={info.workspace} /> : undefined
				}
			>
				<div className="flex h-10 shrink-0 items-center gap-2 px-2 text-xs">
					<LeftSidebarToggle />
					<span
						title={info?.workspace}
						className="min-w-0 flex-1 truncate text-neutral-500"
					>
						{info?.workspace}
					</span>
					{info?.managed && (
						<TerminalToggle
							onToggle={useLayoutStore.getState().toggleTerminal}
						/>
					)}
				</div>
				{sidebar && <Pilot sidebar={sidebar} onInfo={setInfo} />}
			</MainLayout>
		</TooltipProvider>
	);
}
createRoot(document.getElementById('root')!).render(<CoreWindow />);
