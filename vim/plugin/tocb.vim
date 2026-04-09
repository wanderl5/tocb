if exists('g:loaded_tocb')
  finish
endif
let g:loaded_tocb = 1

function! s:tocb_bin() abort
  if executable('tocb')
    return exepath('tocb')
  endif
  if filereadable('/home/cy/tools/tocb') && executable('/home/cy/tools/tocb')
    return '/home/cy/tools/tocb'
  endif
  return ''
endfunction

function! s:write_text_to_tempfile(text) abort
  let l:tmp = tempname()
  call writefile(split(a:text, "\n", 1), l:tmp, 'b')
  return l:tmp
endfunction

function! s:selected_text() abort
  let l:start = getpos("'<")
  let l:end = getpos("'>")

  if l:start[1] == 0 || l:end[1] == 0
    return ''
  endif

  if l:start[1] > l:end[1] || (l:start[1] == l:end[1] && l:start[2] > l:end[2])
    let [l:start, l:end] = [l:end, l:start]
  endif

  let l:lines = getline(l:start[1], l:end[1])
  if empty(l:lines)
    return ''
  endif

  let l:end_col = l:end[2]
  if len(l:lines) == 1
    let l:end_col = min([l:end_col, strlen(l:lines[0])])
    return strpart(l:lines[0], l:start[2] - 1, l:end_col - l:start[2] + 1)
  endif

  let l:lines[0] = strpart(l:lines[0], l:start[2] - 1)
  let l:lines[-1] = strpart(l:lines[-1], 0, min([l:end_col, strlen(l:lines[-1])]))
  return join(l:lines, "\n")
endfunction

function! s:copy_visual_to_tocb() abort
  let l:bin = s:tocb_bin()
  if empty(l:bin)
    echohl ErrorMsg
    echom 'tocb not found in PATH'
    echohl None
    return
  endif

  let l:text = s:selected_text()
  if empty(l:text)
    echohl WarningMsg
    echom 'No visual selection to copy'
    echohl None
    return
  endif

  let l:tmp = s:write_text_to_tempfile(l:text)
  try
    execute 'silent !' . shellescape(l:bin) . ' --quiet ' . shellescape(l:tmp)
  finally
    call delete(l:tmp)
  endtry

  redraw!
  echom 'Copied visual selection via tocb'
endfunction

command! ToCb call <SID>copy_visual_to_tocb()
xnoremap <silent> <leader>y :<C-u>ToCb<CR>
