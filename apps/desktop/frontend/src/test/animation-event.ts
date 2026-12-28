// React checks for this constructor at import time to choose the event name.
if (!('AnimationEvent' in window)) {
	Object.defineProperty(window, 'AnimationEvent', {
		value: Event,
		configurable: true,
	});
}
