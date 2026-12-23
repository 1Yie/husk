import type { ReactNode } from 'react';
import { EmptyAsciiLogo } from './chat-stream/empty-ascii-logo';

export function EmptyHeading({
	sessionKey,
	children,
}: {
	sessionKey?: string;
	children: ReactNode;
}) {
	return (
		<>
			<EmptyAsciiLogo sessionKey={sessionKey} />
			<h2
				className="text-center text-[22px] leading-snug font-normal
					tracking-tight [overflow-wrap:anywhere] text-neutral-700"
			>
				{children}
			</h2>
		</>
	);
}
