import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App } from './App';
import './tong/theme.css';
import './styles.css';
import './console.css';

createRoot(document.getElementById('root')!).render(<StrictMode><App /></StrictMode>);
