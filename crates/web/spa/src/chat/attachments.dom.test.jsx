// @vitest-environment jsdom
// ConversationInput attachment affordances: paperclip picker, clipboard file
// paste, pasted data URI / image URL recognition, thumbnail removal, error
// text, send-button gating for an image-only draft, image-only Enter and
// drag&drop. The transport itself is covered by attachmentsFlow.dom.test.jsx.
import '../test/setup-dom.js';
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { ConversationInput } from './conversationInput.jsx';

const PNG = 'data:image/png;base64,iVBORw0KGgo=';
const attachment = (id = 'a1') => ({ id, dataUrl: PNG, name: 'a.png', size: 8 });
const pngFile = () => new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'a.png', { type: 'image/png' });

const renderInput = (props = {}) => render(
  <ConversationInput value="" onChange={() => {}} onSubmit={() => {}} {...props} />,
);
const textarea = (container) => container.querySelector('textarea.ant-sender-input');

describe('attachment affordances', () => {
  it('renders the paperclip + hidden multi-file input and forwards picked files', () => {
    const onAttachFiles = vi.fn();
    const { container } = renderInput({ onAttachFiles });
    const button = screen.getByLabelText('添加图片');
    expect(button.className).toContain('oc-chat-attach-btn');
    const input = screen.getByTestId('attach-image-input');
    expect(input.getAttribute('accept')).toContain('image/png');
    expect(input.hasAttribute('multiple')).toBe(true);
    const file = pngFile();
    fireEvent.change(input, { target: { files: [file] } });
    expect(onAttachFiles).toHaveBeenCalledWith([file]);
    expect(textarea(container)).toBeTruthy();
  });

  it('does not render the attach trigger when no handler is wired', () => {
    renderInput();
    expect(screen.queryByLabelText('添加图片')).toBeNull();
    expect(screen.queryByTestId('attach-image-input')).toBeNull();
  });

  it('hands clipboard files to onAttachFiles', () => {
    const onAttachFiles = vi.fn();
    const { container } = renderInput({ onAttachFiles });
    const file = pngFile();
    fireEvent.paste(textarea(container), {
      clipboardData: { files: [file], getData: () => '' },
    });
    expect(onAttachFiles).toHaveBeenCalledWith([file]);
  });

  it('claims a pasted data URI and an image URL, but leaves plain text alone', () => {
    const onAttachText = vi.fn(() => true);
    const { container } = renderInput({ onAttachText });
    const canceled = fireEvent.paste(textarea(container), {
      clipboardData: { files: [], getData: () => PNG },
    });
    expect(onAttachText).toHaveBeenCalledWith(PNG);
    expect(canceled).toBe(false); // preventDefault: not inserted as text

    onAttachText.mockReturnValue(false);
    const plain = fireEvent.paste(textarea(container), {
      clipboardData: { files: [], getData: () => 'hello' },
    });
    expect(onAttachText).toHaveBeenLastCalledWith('hello');
    expect(plain).toBe(true); // default insertion kept
  });

  it('renders thumbnails, removes one by id and shows the attach error', () => {
    const onRemove = vi.fn();
    const { container } = renderInput({
      attachments: [attachment('a1'), { ...attachment('a2'), name: 'b.png' }],
      onRemoveAttachment: onRemove,
      attachError: '最多附带 6 张图片',
    });
    const thumbs = container.querySelectorAll('.oc-chat-attachment img');
    expect(thumbs).toHaveLength(2);
    expect(thumbs[0].getAttribute('src')).toBe(PNG);
    expect(screen.getByRole('alert').textContent).toBe('最多附带 6 张图片');
    fireEvent.click(screen.getByLabelText('移除图片 a.png'));
    expect(onRemove).toHaveBeenCalledWith('a1');
  });

  it('enables the send button for an image-only draft and submits it on Enter', () => {
    const onSubmit = vi.fn();
    const plain = renderInput();
    expect(plain.container.querySelector('.oc-chat-send-btn').disabled).toBe(true);
    const { container } = renderInput({ onSubmit, attachments: [attachment()] });
    expect(container.querySelector('.oc-chat-send-btn').disabled).toBe(false);
    fireEvent.keyDown(textarea(container), { key: 'Enter', code: 'Enter', keyCode: 13 });
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit).toHaveBeenCalledWith('', 'steer');
  });

  it('keeps the send button disabled while the composer is disabled', () => {
    const { container } = renderInput({ disabled: true, attachments: [attachment()] });
    expect(container.querySelector('.oc-chat-send-btn').disabled).toBe(true);
    const onSubmit = vi.fn();
    fireEvent.keyDown(textarea(container), { key: 'Enter', keyCode: 13 });
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('accepts drag&drop files when a handler is wired', () => {
    const onAttachFiles = vi.fn();
    const { container } = renderInput({ onAttachFiles });
    const file = pngFile();
    const zone = container.firstElementChild;
    fireEvent.dragOver(zone, { dataTransfer: { types: ['Files'] } });
    expect(container.querySelector('.oc-chat-drop-active')).toBeTruthy();
    fireEvent.drop(zone, { dataTransfer: { files: [file] } });
    expect(onAttachFiles).toHaveBeenCalledWith([file]);
  });
});
