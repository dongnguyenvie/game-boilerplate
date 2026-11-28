// Entry of the web client.
import { start } from './app/start';

start(document.querySelector<HTMLCanvasElement>('#game'), document.querySelector<HTMLElement>('#hud'));
