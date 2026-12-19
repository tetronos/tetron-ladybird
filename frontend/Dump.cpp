/*
 * --dump URL: print a page as text, after its scripts have run, and exit.
 *
 * The text is made in the page by a script, which knows what is shown and what
 * is a block. It runs again and again; once the load has finished and the text
 * has stayed the same for --wait, it is printed.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include "Dump.h"

#include <AK/LexicalPath.h>
#include <AK/StringBuilder.h>
#include <LibCore/EventLoop.h>
#include <LibCore/System.h>
#include <LibCore/Timer.h>
#include <LibGfx/SystemTheme.h>
#include <LibWebView/HeadlessWebView.h>
#include <LibWebView/URL.h>
#include <LibWebView/Utilities.h>

#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

#include "TetronApplication.h"

namespace Tetron {

static constexpr auto text_marker = "\x01tetron-dump\n"sv;
static constexpr auto error_marker = "\x01tetron-dump-error\n"sv;
// A page that never stops changing is printed this long after it loaded.
static constexpr i64 settle_limit_ms = 10000;

// Called with (columns, links, search): the page as text, or for --search the
// results of the DuckDuckGo results page. Links are numbered and
// listed at the end, as lynx -dump does.
static constexpr StringView dump_script = R"~~~(((W,LINKS,SEARCH)=>{
const out=[],links=new Map();let cur='',line=null,pre=false,gap=false,brk=false,indent='',mark='',link=null,count=0;
const wide=/[ᄀ-ᅟ⺀-꓏가-힣豈-﫿︰-﹏＀-｠￠-￦\u{1f300}-\u{1faff}\u{20000}-\u{3fffd}]/u;
const len=s=>{let n=0;for(const c of s)n+=wide.test(c)?2:1;return n;};
const put=s=>out.push(s.replace(/ /g,' ').trimEnd());
const blank=()=>{if(out.length&&out[out.length-1]!=='')out.push('');};
function flush(){
 brk=false;
 const l=line,text=l&&l.pre?cur:cur.replace(/ +/g,' ').trim();cur='';line=null;
 if(!l||!text.trim())return;
 let lead=l.lead;const hang=l.hang;
 if(l.gap)blank();
 if(l.pre||!W){put(lead+text);return;}
 let row='';
 for(let word of text.split(' ')){
  if(row&&len(lead+row+' '+word)>W){put(lead+row);lead=hang;row='';}
  while(!row&&len(lead+word)>W&&W>len(lead)+1){
   let head='';for(const c of word){if(len(lead+head+c)>W)break;head+=c;}
   put(lead+head);lead=hang;word=word.slice(head.length);}
  row=row?row+' '+word:word;}
 if(row)put(lead+row);}
// Text joins the current line. A block boundary (brk) starts a new one only
// when text follows it, so empty boxes break nothing. A line keeps the indent,
// list mark and spacing it started with.
function emit(s){
 if(brk)flush();
 if(!line){
  if(!pre&&!s.trim())return;
  line={lead:indent+mark,hang:indent+' '.repeat(mark.length),pre,gap};mark='';gap=false;}
 if(link&&s.trim()){
  const at=s.length-s.trimStart().length;
  s=s.slice(0,at)+ref(link)+s.slice(at);link=null;}
 count++;cur+=s;}
const space=()=>{if(!brk&&cur&&!cur.endsWith(' ')&&!pre)cur+=' ';};
const newline=()=>{if(line&&!brk)flush();else{flush();blank();}};
function text(s){
 if(!pre){emit(s.replace(/[ \t\r\n\f]+/g,' '));return;}
 s.split('\n').forEach((part,i)=>{if(i)newline();if(part)emit(part);});}
function ref(url){
 if(url.startsWith('data:'))url=url.slice(0,60)+'...';
 if(!links.has(url))links.set(url,links.size+1);
 return '['+links.get(url)+']';}
const kids=e=>{
 if(e.shadowRoot)return e.shadowRoot.childNodes;
 if(e.localName==='slot'){const a=e.assignedNodes();if(a.length)return a;}
 return e.childNodes;};
function control(e){
 const t=e.localName==='input'?e.type:e.localName;
 if(t==='hidden')return;
 space();
 if(t==='checkbox')emit(e.checked?'[x]':'[ ]');
 else if(t==='radio')emit(e.checked?'(*)':'( )');
 else if(t==='submit'||t==='button'||t==='reset')emit('[ '+(e.value||(t==='reset'?'Reset':'Submit'))+' ]');
 else if(t==='image')emit('[ '+(e.alt||'Submit')+' ]');
 else if(t==='select')emit('['+[...e.selectedOptions].map(o=>o.label).join(', ')+' v]');
 else if(t==='password')emit('['+'*'.repeat(e.value.length||4)+']');
 else emit('['+(e.value||e.placeholder||'____')+']');
 space();}
function walk(node,shown){
 if(node.nodeType===3){if(shown)text(node.data);return;}
 if(node.nodeType!==1)return;
 const e=node,t=e.localName;
 if(t==='script'||t==='style'||t==='template'||t==='svg')return;
 const cs=getComputedStyle(e),d=cs.display;
 if(d==='none')return;
 shown=cs.visibility==='visible';
 if(t==='br'){newline();return;}
 if(t==='hr'){flush();emit('-'.repeat(Math.min(W||40,40)));flush();return;}
 if(t==='img'){if(shown&&e.alt)text(' ['+e.alt+'] ');return;}
 if(t==='input'||t==='select'||t==='textarea'){if(shown&&cs.opacity!=='0')control(e);return;}
 if(t==='iframe'){
  let body=null;try{body=e.contentDocument&&e.contentDocument.body;}catch(x){}
  if(body){brk=true;walk(body,shown);brk=true;}return;}
 const block=!d.startsWith('inline')&&d!=='contents'&&d!=='table-cell'&&!d.startsWith('ruby');
 const list=t==='ul'||t==='ol',nested=list&&!!(e.parentElement&&e.parentElement.closest('li'));
 const spaced=/^(p|h[1-6]|pre|blockquote|table|figure|dl)$/.test(t)||(list&&!nested);
 const wasPre=pre,wasIndent=indent;
 const before=count,brk0=brk,gap0=gap;
 if(block){brk=true;if(spaced)gap=true;}
 else if(d==='table-cell'&&!brk&&cur.trim())cur=cur.trimEnd()+'  ';
 if(block&&(/^pre/.test(cs.whiteSpace)||cs.whiteSpaceCollapse==='preserve'))pre=true;
 if(t==='li'){
  const p=e.parentElement;
  mark=p&&p.localName==='ol'?(p.start+[...p.children].filter(c=>c.localName==='li').indexOf(e))+'. ':'* ';}
 else if(t==='blockquote'||t==='dd'||nested)indent+='  ';
 const href=LINKS&&shown&&t==='a'&&e.href;
 const linked=typeof href==='string'&&href!==''&&!href.startsWith('javascript:');
 // The number goes before the link's first text, as lynx puts it.
 if(linked)link=href;
 if(t==='button'&&shown){space();emit('[ ');}
 for(const child of kids(e))walk(child,shown);
 if(t==='button'&&shown){cur=cur.trimEnd();emit(' ]');}
 if(linked&&link){
  // No text inside: its label, if it has one.
  const label=e.getAttribute('aria-label')||e.title||'';
  if(label.trim()){space();emit(label);}
  link=null;}
 // A block with no text of its own breaks nothing.
 if(block){if(count===before){brk=brk0;gap=gap0;}else{brk=true;if(spaced)gap=true;}mark='';}
 pre=wasPre;indent=wasIndent;}
const failed=document.querySelector('main button[data-url]');
if(failed&&document.title.startsWith('Can’t reach '))
 return '\x01tetron-dump-error\n'+document.title+': '+document.querySelector('main p').textContent.trim();
function results(){
 const found=[];
 for(const r of document.querySelectorAll('.result:not(.result--ad)')){
  const a=r.querySelector('a.result__a');if(!a)continue;
  // The link goes through DuckDuckGo: the address is its uddg parameter.
  const to=new URL(a.href);const url=to.searchParams.get('uddg')||to.href;
  found.push({title:a.textContent.trim(),url,about:r.querySelector('.result__snippet')});}
 // An "Official site" entry that repeats another result's address adds nothing.
 const bare=u=>u.replace(/\/$/,'');
 const list=found.filter(f=>f.title!=='Official site'||!found.some(o=>o!==f&&bare(o.url)===bare(f.url)));
 list.forEach((f,i)=>{
  const number=(i+1)+'. ';
  gap=true;mark=number;brk=true;emit(f.title);flush();
  indent=' '.repeat(number.length);
  put(indent+f.url);
  if(f.about){brk=true;emit(f.about.textContent.replace(/\s+/g,' ').trim());flush();}
  indent='';});
 return list.length;}
if(SEARCH){
 if(!results()){
  if(!document.querySelector('.no-results'))
   return '\x01tetron-dump-error\nDuckDuckGo gave no result list (it may be asking for a human check)';
  emit('No results.');}}
else if(document.body)walk(document.body,true);
else if(document.documentElement)text(document.documentElement.textContent);
flush();
if(links.size){out.push('','References','');for(const [url,n] of links)out.push(String(n).padStart(4)+'. '+url);}
return '\x01tetron-dump\n'+out.join('\n');
}))~~~"sv;

static i64 now_ms()
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return static_cast<i64>(ts.tv_sec) * 1000 + ts.tv_nsec / 1000000;
}

ErrorOr<int> dump_page(Main::Arguments const& arguments, tetron_dump const& options)
{
    // stdout carries the page text and our errors go to stderr; what Ladybird
    // and its helper processes print is dropped (kept on stderr when tracing).
    auto out_fd = TRY(Core::System::dup(STDOUT_FILENO));
    auto err_fd = TRY(Core::System::dup(STDERR_FILENO));
    TRY(Core::System::fcntl(out_fd, F_SETFD, FD_CLOEXEC));
    TRY(Core::System::fcntl(err_fd, F_SETFD, FD_CLOEXEC));
    auto null_fd = TRY(Core::System::open("/dev/null"sv, O_WRONLY | O_CLOEXEC));
    if (::dup2(null_fd, STDOUT_FILENO) < 0 || (!getenv("TETRON_TRACE") && ::dup2(null_fd, STDERR_FILENO) < 0))
        return Error::from_syscall("dup2"sv, errno);
    TRY(Core::System::close(null_fd));

    auto url = WebView::sanitize_url(StringView { options.url, strlen(options.url) });
    if (!url.has_value()) {
        dprintf(err_fd, "tetron-ladybird: not an address: %s\n", options.url);
        return 2;
    }

    char force_cpu[] = "--force-cpu-painting";
    char profile_option[] = "--profile";
    char temporary_option[] = "--temporary-profile";
    Vector<char*> argv { arguments.argv[0], force_cpu };
    if (options.profile)
        argv.extend({ profile_option, const_cast<char*>(options.profile) });
    else
        argv.append(temporary_option);
    Vector<StringView> strings;
    for (auto* argument : argv)
        strings.append({ argument, strlen(argument) });
    auto argc = static_cast<int>(argv.size());
    argv.append(nullptr);
    auto app = TRY(TetronApplication::create(Main::Arguments { .argc = argc, .argv = argv.data(), .strings = strings.span() }));

    auto theme_path = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
    auto theme = TRY(Gfx::load_system_theme(theme_path.string()));
    auto view = WebView::HeadlessWebView::create(move(theme), { 1024, 768 });

    auto const script = MUST(String::formatted("{}({},{},{})", dump_script, options.width, options.links ? "true"sv : "false"sv, options.search ? "true"sv : "false"sv));
    ByteString text;
    bool have_text = false;
    bool done = false;
    i64 loaded_at = 0;
    i64 changed_at = 0;
    i64 asked_at = 0;
    auto const started_at = now_ms();

    auto finish = [&](int status) {
        if (done)
            return;
        done = true;
        Core::EventLoop::current().quit(status);
    };
    auto fail = [&](StringView message) {
        dprintf(err_fd, "tetron-ladybird: %.*s\n", static_cast<int>(message.length()), message.characters_without_null_termination());
        finish(1);
    };
    auto print = [&] {
        size_t written = 0;
        auto line = ByteString::formatted("{}\n", text);
        while (written < line.length()) {
            auto n = write(out_fd, line.characters() + written, line.length() - written);
            if (n <= 0)
                break;
            written += n;
        }
        finish(0);
    };

    // The first document is about:blank: its load is not the page's.
    // A question asked of the document before is never answered.
    view->on_top_level_navigation_commit = [&] { asked_at = 0; };
    view->on_load_finish = [&](URL::URL const& loaded) {
        asked_at = 0;
        // A profile that offers to trust certificates: nobody is here to answer.
        if (loaded.serialize() == "about:certificate"sv)
            return fail("the site's certificate can not be verified"sv);
        if (loaded.serialize() != "about:blank"sv || url->serialize() == "about:blank"sv)
            loaded_at = now_ms();
        if (getenv("TETRON_TRACE"))
            dprintf(err_fd, "dump: load finished at %lld ms: %s\n", static_cast<long long>(now_ms() - started_at), loaded.serialize().to_byte_string().characters());
    };
    view->on_web_content_crashed = [&](auto) { fail("the page process ended"sv); };
    // Dialogs would stop the page's scripts: close them.
    view->on_request_alert = [&](auto const&) { Core::deferred_invoke([&] { view->alert_closed(); }); };
    view->on_request_confirm = [&](auto const&) { Core::deferred_invoke([&] { view->confirm_closed(false); }); };
    view->on_request_prompt = [&](auto const&, auto const&) { Core::deferred_invoke([&] { view->prompt_closed({}); }); };

    view->on_received_js_console_result = [&](WebView::DebuggerValue result) {
        asked_at = 0;
        if (done || result.type != WebView::DebuggerValueType::String)
            return;
        auto answer = result.text.to_utf8();
        auto bytes = answer.bytes_as_string_view();
        if (loaded_at && bytes.starts_with(error_marker))
            return fail(bytes.substring_view(error_marker.length()));
        if (!bytes.starts_with(text_marker))
            return;
        auto now = now_ms();
        auto latest = ByteString { bytes.substring_view(text_marker.length()) };
        if (getenv("TETRON_TRACE"))
            dprintf(err_fd, "dump: text at %lld ms, %zu bytes%s\n", static_cast<long long>(now - started_at), latest.length(), have_text && latest == text ? "" : ", changed");
        if (!have_text || latest != text) {
            text = move(latest);
            have_text = true;
            changed_at = now;
        }
        if (loaded_at && (now - max(changed_at, loaded_at) >= options.wait_ms || now - loaded_at >= max<i64>(settle_limit_ms, options.wait_ms)))
            print();
    };

    auto timer = Core::Timer::create_repeating(AK::Duration::from_milliseconds(150), [&] {
        if (done)
            return;
        auto now = now_ms();
        if (now - started_at >= static_cast<i64>(options.timeout_s) * 1000) {
            if (!have_text || text.is_empty())
                return fail("timed out"sv);
            dprintf(err_fd, "tetron-ladybird: timed out, the page may be incomplete\n");
            return print();
        }
        // One question at a time; asked again if a navigation lost the answer.
        if (asked_at && now - asked_at < 3000)
            return;
        asked_at = now;
        view->js_console_input(script);
    });

    view->load_from_browser_ui(*url);
    timer->start();
    return app->execute();
}

}
