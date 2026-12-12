import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import { mountWatch3DRenderer } from './renderer';
import { createWatch3DStreamController } from './sync';
import type { Watch3DRuntimeFactory } from './types/runtime';
import './index.css';

const rootEl = document.getElementById('root');
if (!rootEl) {
  throw new Error('Watch3D root element (#root) not found');
}

const runtime: Watch3DRuntimeFactory = {
  mountRenderer: mountWatch3DRenderer,
  createStreamController: createWatch3DStreamController,
};

createRoot(rootEl).render(
  <StrictMode>
    <App runtime={runtime} />
  </StrictMode>,
);
