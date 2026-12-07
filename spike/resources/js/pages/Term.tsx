import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { useEffect, useRef } from 'react';

export default function Term({ wsUrl }: { wsUrl: string }) {
    const el = useRef<HTMLDivElement>(null);

    useEffect(() => {
        const term = new Terminal({ fontSize: 14 });
        const fit = new FitAddon();
        term.loadAddon(fit);
        term.open(el.current!);
        fit.fit();
        const ws = new WebSocket(wsUrl);
        ws.binaryType = 'arraybuffer';
        const sendSize = () => ws.readyState === 1 && ws.send(`\u0001resize:${term.cols},${term.rows}`);
        ws.onopen = () => {
            sendSize();
            setTimeout(() => ws.send('echo BEACON-$((6*7))\r'), 800);
        };
        let seen = '';
        let reported = false;
        ws.onmessage = (e) => {
            const bytes = new Uint8Array(e.data as ArrayBuffer);
            term.write(bytes);
            seen += new TextDecoder().decode(bytes);
            if (!reported && seen.includes('BEACON-42')) {
                reported = true;
                void fetch(`/beacon?page=term&shell_output=BEACON-42&cols=${term.cols}&rows=${term.rows}`);
            }
        };
        const input = term.onData((d) => ws.send(d));
        const onResize = () => {
            fit.fit();
            sendSize();
        };
        window.addEventListener('resize', onResize);
        return () => {
            window.removeEventListener('resize', onResize);
            input.dispose();
            ws.close();
            term.dispose();
        };
    }, [wsUrl]);

    return <div ref={el} data-testid="term" style={{ height: '100vh', width: '100vw' }} />;
}
