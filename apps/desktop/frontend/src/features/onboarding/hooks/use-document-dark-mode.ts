import { useEffect, useState } from 'react';

/** Track the active `.dark` class on `<html>` so GradientASCII flips `lightMode` live. */
export function useDocumentDarkMode() {
	const [dark, setDark] = useState(
		() =>
			typeof document !== 'undefined' &&
			document.documentElement.classList.contains('dark')
	);
	useEffect(() => {
		const root = document.documentElement;
		const sync = () => setDark(root.classList.contains('dark'));
		sync();
		const observer = new MutationObserver(sync);
		observer.observe(root, { attributes: true, attributeFilter: ['class'] });
		return () => observer.disconnect();
	}, []);
	return dark;
}
