import {feedOccurrences} from './calendar-core.js';
self.onmessage=({data})=>{try{self.postMessage({events:feedOccurrences(data.text,data.source,data.start,data.end)});}catch(error){self.postMessage({error:error.message});}};
