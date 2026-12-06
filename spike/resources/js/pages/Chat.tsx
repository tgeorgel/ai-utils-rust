import { Conversation, ConversationContent } from '@/components/ai-elements/conversation';
import { Message, MessageContent, MessageResponse } from '@/components/ai-elements/message';
import { useConnectionStatus, useEchoPublic } from '@laravel/echo-react';
import { useState } from 'react';

type ChatMessage = { id: string; role: 'user' | 'assistant'; text: string };

export default function Chat({ messages: initial }: { messages: ChatMessage[] }) {
    const [messages, setMessages] = useState(initial);
    const status = useConnectionStatus();
    const [run, setRun] = useState<string>();

    useEchoPublic<ChatMessage>('run.spike', '.message', (m) => setMessages((all) => [...all, m]));

    return (
        <div className="mx-auto flex h-screen max-w-2xl flex-col p-6">
            <p className="text-sm text-neutral-500" data-testid="status">
                reverb: {status} {run && `· run pid ${run}`}
            </p>
            <button
                className="w-fit rounded border px-3 py-1 text-sm"
                onClick={() => void fetch('/launch').then(async (r) => setRun(await r.text()))}
            >
                Launch run
            </button>
            <Conversation className="flex-1">
                <ConversationContent>
                    {messages.map((m) => (
                        <Message from={m.role} key={m.id}>
                            <MessageContent>
                                <MessageResponse>{m.text}</MessageResponse>
                            </MessageContent>
                        </Message>
                    ))}
                </ConversationContent>
            </Conversation>
        </div>
    );
}
